#[path = "../src/disk_health.rs"]
mod disk_health;
#[path = "../src/wmi_native.rs"]
mod wmi_native;

fn main() {
    let index = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    let serial=std::env::args().nth(2).unwrap_or_default();
    let model=std::env::args().nth(3).unwrap_or_default();
    let health = disk_health::get_disk_health(index,&serial,&model);
    println!("drive_index={index}");
    println!("status={}", health.status);
    println!("temperature_c={:?}", health.temperature_c);
    println!("power_on_hours={:?}", health.power_on_hours);
    println!("power_cycle_count={:?}", health.power_cycle_count);
    println!("health_diagnostics={}",health.diagnostics);
}
