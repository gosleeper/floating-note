#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod anki;
mod attachments;
mod desktop;
mod geometry;
mod status;
mod storage;
mod updater;
mod vocab;

fn main() {
    desktop::run();
}
