//! Test aid, never shipped: runs the Windows 7 Client's own service-profile and state-folder
//! checks and prints what they decide. Used by win7-tests/Guest-R15.ps1.
#![allow(dead_code)]
#[path = "../src/product_contract.rs"]
mod product_contract;

fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("service_profile={:?}", product_contract::service_profile());
        println!("local_data_dir={}", product_contract::local_data_dir().display());
        println!("ensure={:?}", product_contract::ensure_private_service_state_dir());
    }
}
