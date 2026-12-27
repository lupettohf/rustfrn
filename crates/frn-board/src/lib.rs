//! FRN client for radio boards such as the KV4P HT: everything that does not
//! touch the hardware, so that it can be tested on a computer.
pub mod app;
pub mod audio;
pub mod board;
pub mod frn;
pub mod gateway;
pub mod radio;
pub mod settings;
pub mod web;
