//! Files: the file systems they are in, and what programs have open.

mod devfs;
mod diskfs;
mod mount;
mod node_file;
mod open_file;
pub mod pipe;
mod ramfs;

pub use mount::{create, mount_root, read_directory, stat, unlink, unmount_root};
pub use node_file::NodeFile;
pub use open_file::OpenFile;
