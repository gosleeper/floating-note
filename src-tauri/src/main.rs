#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desktop;
mod geometry;
mod status;
mod storage;

fn main() {
    desktop::run();
}
