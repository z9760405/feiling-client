//! Guest-only disposable HTTP fixture; no installed session or production requests.
use std::{io::{BufRead,BufReader,Write},net::TcpListener,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
pub fn run() {
    let output=std::env::current_exe().unwrap().parent().unwrap().join("notification-result.json");
    if output.exists(){return;}
    let listener=TcpListener::bind("127.0.0.1:0").unwrap(); let addr=listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let state=Arc::new(Mutex::new((false,false,0usize)));let stop=Arc::new(AtomicBool::new(false));
    let s=state.clone();let done=stop.clone();
    let server=std::thread::spawn(move || {
        let deadline=Instant::now()+Duration::from_secs(90);
        while !done.load(Ordering::SeqCst) && Instant::now()<deadline {
            let (mut socket,_)=match listener.accept(){Ok(v)=>v,Err(_)=>{std::thread::sleep(Duration::from_millis(10));continue;}};
            // Explicitly reset accepted sockets; Winsock may inherit listener nonblocking mode.
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut reader=BufReader::new(socket.try_clone().unwrap());let mut first=String::new();
            if reader.read_line(&mut first).is_err(){continue;}
            let mut cookie=false;
            loop {let mut line=String::new();if reader.read_line(&mut line).unwrap_or(0)==0 || line=="\r\n"{break;}cookie|=line.to_ascii_lowercase().starts_with("cookie:");}
            let mut parts=first.split_whitespace();let method=parts.next().unwrap_or("");let path=parts.next().unwrap_or("");
            let mut v=s.lock().unwrap();v.2+=1;
            let (code,body)=if cookie || path.contains("forbidden") {(403,serde_json::json!({"error":"denied"}))}
            else if path.contains("failure"){(500,serde_json::json!({"error":"injected"}))}
            else if method=="GET" && path.starts_with("/api/notifications?") {
                let rows=if !v.1 && (path.contains("include_read=true") || !v.0){vec![serde_json::json!({"notification_id":"fixture","title":"Win7 test","content":"isolated","notification_type":"system","created_at":"2026-10-23T00:00:00Z","is_read":v.0})]}else{vec![]};
                (200,serde_json::json!({"notifications":rows}))
            } else if method=="PATCH" && path=="/api/notifications/fixture/read"{v.0=true;(200,serde_json::json!({"success":true}))}
            else if method=="DELETE" && path=="/api/notifications/fixture"{v.1=true;(200,serde_json::json!({"success":true}))}
            else {(404,serde_json::json!({"error":"unknown route"}))};
            let body=body.to_string();let _=socket.write_all(format!("HTTP/1.1 {code} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes());
        }
    });
    let profile=tempfile::tempdir().unwrap();
    let result=tokio::runtime::Runtime::new().unwrap().block_on(async {
        let c=crate::api::ApiClient::notification_fixture(addr,profile.path().join("session.json"));
        let initial=c.get_notifications(false).await.map_err(|error| {
            let _=std::fs::write(output.with_file_name("notification-transport-error.txt"),format!("{error:?}"));
            "initial GET"
        })?;
        if initial.notifications.len()!=1 || initial.notifications[0].is_read{return Err("initial state");}
        c.mark_notification_as_read("fixture").await.map_err(|e| failure(&output, "PATCH read", e))?;
        if !c.get_notifications(false).await.map_err(|e| failure(&output, "unread GET", e))?.notifications.is_empty(){return Err("still unread");}
        let read=c.get_notifications(true).await.map_err(|e| failure(&output, "all GET", e))?;
        if read.notifications.len()!=1 || !read.notifications[0].is_read{return Err("read state lost");}
        c.mark_notification_as_read("fixture").await.map_err(|e| failure(&output, "repeat PATCH", e))?;
        if c.delete_notification("forbidden").await.is_ok(){return Err("403 swallowed");}
        if c.mark_notification_as_read("failure").await.is_ok(){return Err("500 swallowed");}
        if c.get_notifications(true).await.map_err(|e| failure(&output, "failure GET", e))?.notifications.len()!=1{return Err("failed request changed state");}
        c.delete_notification("fixture").await.map_err(|e| failure(&output, "DELETE", e))?;
        c.delete_notification("fixture").await.map_err(|e| failure(&output, "repeat DELETE", e))?;
        let reopened=crate::api::ApiClient::notification_fixture(addr,profile.path().join("second.json"));
        if !reopened.get_notifications(true).await.map_err(|e| failure(&output, "reopen GET", e))?.notifications.is_empty(){return Err("deleted notice reappeared");}
        if profile.path().join("session.json").exists(){return Err("session written");}
        Ok::<_,&str>("PASS: unread/read/reload, repeated read, delete/reload, repeated delete, 403/500 propagation, failure preserves data, no session access")
    });
    stop.store(true,Ordering::SeqCst);let _=server.join();
    std::fs::write(output,serde_json::to_vec_pretty(&serde_json::json!({"scope":"Win7 localhost fixture, not production/UI","result":result,"requests":state.lock().unwrap().2})).unwrap()).unwrap();
}

fn failure(output: &std::path::Path, stage: &'static str, error: impl std::fmt::Debug) -> &'static str {
    let _=std::fs::write(output.with_file_name("notification-transport-error.txt"),format!("{stage}: {error:?}"));
    stage
}
