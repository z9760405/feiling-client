//! Destructive only inside a freshly-created, labelled 128 MiB test VHD in Win7.
use crate::legacy_transaction::Transaction;
use std::{fs::{self, File}, io::Write, path::{Path, PathBuf}};
use sha2::{Digest, Sha256};

fn hash(path: &Path) -> String { format!("{:x}", Sha256::digest(fs::read(path).unwrap())) }

fn guard() -> PathBuf {
    assert_eq!(std::env::var("COMPUTERNAME").unwrap().to_uppercase(), "USER-PC");
    let root=PathBuf::from(r"R:\");
    assert_eq!(fs::read(root.join("FEILING_ROUND13_GUARD")).unwrap(), b"DISPOSABLE_128M_VHD_ONLY");
    #[link(name="kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(path:*const u16, available:*mut u64, total:*mut u64, free:*mut u64)->i32;
        fn GetVolumeInformationW(path:*const u16,name:*mut u16,size:u32,serial:*mut u32,max:*mut u32,flags:*mut u32,fs:*mut u16,fs_size:u32)->i32;
    }
    let path:Vec<u16>="R:\\".encode_utf16().chain(Some(0)).collect();
    let(mut available,mut total,mut free)=(0,0,0);
    assert_ne!(unsafe{GetDiskFreeSpaceExW(path.as_ptr(),&mut available,&mut total,&mut free)},0);
    assert!(total>100*1024*1024 && total<140*1024*1024);
    let mut name=[0u16;64]; let mut serial=0;let mut max=0;let mut flags=0;let mut filesystem=[0u16;64];
    assert_ne!(unsafe{GetVolumeInformationW(path.as_ptr(),name.as_mut_ptr(),64,&mut serial,&mut max,&mut flags,filesystem.as_mut_ptr(),64)},0);
    let text=|v:&[u16]|String::from_utf16_lossy(&v[..v.iter().position(|n|*n==0).unwrap()]);
    assert_eq!(text(&name),"FEILING_R13");assert_eq!(text(&filesystem),"NTFS");
    println!("VERIFIED_VHD_SIZE={total} FREE={free} SERIAL={serial}");
    root
}

fn fill(root:&Path)->PathBuf {
    let p=root.join("bounded-filler.bin");
    let mut f=File::options().write(true).create_new(true).open(&p).unwrap();
    let bytes=vec![0x5au8;1024*1024];let mut written=0u64;
    loop {
        assert!(written<140*1024*1024,"Bounded VHD guard failed");
        match f.write_all(&bytes) {
            Ok(())=>written+=bytes.len() as u64,
            Err(error)=>{assert!(matches!(error.raw_os_error(),Some(112)|Some(39)),"Unexpected fill error: {error}");println!("REAL_DISK_FULL_OS_ERROR={:?} AFTER={written}",error.raw_os_error());break;}
        }
    }
    drop(f);p
}

fn fixture(root:&Path,name:&str)->(PathBuf,String) {
    let parent=root.join(name);fs::create_dir(&parent).unwrap();
    let target=parent.join("FeilingClient");fs::create_dir(&target).unwrap();
    fs::write(target.join("FeilingClient.exe"),vec![0x41;8*1024*1024]).unwrap();
    fs::write(parent.join("session.json"),b"fixture-auth-preserved").unwrap();
    fs::write(parent.join("device-uuid"),b"fixture-uuid-preserved").unwrap();
    let before=hash(&target.join("FeilingClient.exe"));(target,before)
}

#[test]
#[ignore="Requires freshly mounted guarded 128 MiB NTFS test VHD in authorized Win7 VM"]
fn actual_ntfs_full_backup_and_restore_retry() {
    let root=guard();
    let(target,before)=fixture(&root,"backup-case");let filler=fill(&root);
    let result=Transaction::begin(&target);
    assert!(result.is_err(),"Disk full backup must abort");
    println!("BACKUP_REJECTED={}",result.err().unwrap());
    assert_eq!(hash(&target.join("FeilingClient.exe")),before);
    assert!(!target.with_extension("legacy-recovery").join("prepared.json").exists());
    fs::remove_file(filler).unwrap();
    println!("DISK_FULL_BACKUP_PRESERVED_CURRENT_PROGRAM");

    let(target,before)=fixture(&root,"restore-case");let tx=Transaction::begin(&target).unwrap();
    fs::write(target.join("FeilingClient.exe"),vec![0x42;8*1024*1024]).unwrap();
    let updated=hash(&target.join("FeilingClient.exe"));let filler=fill(&root);
    let result=tx.restore_pending();assert!(result.is_err(),"Full-disk restore must not report success");
    println!("RESTORE_REJECTED={}",result.unwrap_err());
    assert_eq!(hash(&target.join("FeilingClient.exe")),updated);
    assert_eq!(hash(&target.with_extension("legacy-recovery").join("backup/FeilingClient.exe")),before);
    assert!(!target.with_extension("legacy-recovery").join("recovered").exists());
    drop(tx);fs::remove_file(filler).unwrap();
    Transaction::recover(&target).unwrap();
    assert_eq!(hash(&target.join("FeilingClient.exe")),before);
    for parent in [root.join("backup-case"),root.join("restore-case")] {
        assert_eq!(fs::read(parent.join("session.json")).unwrap(),b"fixture-auth-preserved");
        assert_eq!(fs::read(parent.join("device-uuid")).unwrap(),b"fixture-uuid-preserved");
    }
    println!("DISK_FULL_RESTORE_RETRY_PRESERVED_BACKUP_AND_IDENTITIES");
}
