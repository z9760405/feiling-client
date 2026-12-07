use std::future::Future;
use std::sync::OnceLock;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

pub fn spawn(future: impl Future<Output = ()> + Send + 'static) {
    // HTTP connections in the shared ApiClient pool can outlive their first caller.
    // Keep their executor alive until process exit, not just until one job finishes.
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("feiling-background")
                .enable_all()
                .build()
                .expect("Failed to create background runtime")
        })
        .spawn(future);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::time::Duration;

    fn request(stream: &mut TcpStream) {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
            assert!(bytes.len() < 8192);
        }
    }

    #[test]
    fn completed_background_job_keeps_shared_http_connection_alive() {
        let timeout = Duration::from_secs(5);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (second_started_tx, second_started_rx) = tokio::sync::oneshot::channel();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + timeout;
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("accept: {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(timeout)).unwrap();
            stream.set_write_timeout(Some(timeout)).unwrap();
            request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
            // Require reuse of the connection established by the background runtime.
            request(&mut stream);
            second_started_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(250));
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .http1_only()
            .timeout(timeout)
            .build()
            .unwrap();
        let background_client = client.clone();
        let background_url = url.clone();
        let (first_done_tx, first_done_rx) = mpsc::channel();
        spawn(async move {
            let first = background_client.get(background_url).send().await.unwrap();
            assert_eq!(first.text().await.unwrap(), "ok");
            first_done_tx.send(()).unwrap();
            second_started_rx.await.unwrap();
            // Completing this job must not destroy the HTTP dispatch task.
        });
        first_done_rx.recv_timeout(timeout).unwrap();
        let ui = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = ui.block_on(async { client.get(url).send().await?.text().await });
        server.join().unwrap();
        assert_eq!(result.unwrap(), "ok");
    }
}
