//! The views module contains the components for all Layouts and Routes for our app.

mod login;
pub use login::Login;

mod dashboard;
pub use dashboard::Dashboard;
// Sidebar is pub and used via crate::views::dashboard::Sidebar in other views

mod update;
pub use update::Update;

mod notifications;
pub use notifications::Notifications;

mod software_list;
pub use software_list::SoftwareList;

mod toolbox;
pub use toolbox::Toolbox;

mod device_info;
pub use device_info::DeviceInfo;
pub mod device_note;
pub mod privacy_card;
