//! Building blocks shared by the FRN server and client.
#[cfg(feature = "host")]
pub mod charset;
pub mod gsm;
pub mod id;
#[cfg(feature = "host")]
pub mod fsutil;
#[cfg(feature = "host")]
pub mod ini;
#[cfg(feature = "host")]
pub mod wav;
pub mod chan;
pub mod proto;
#[cfg(feature = "host")]
pub mod process;
pub mod value;
#[cfg(feature = "host")]
pub mod log;
