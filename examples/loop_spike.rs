//! PROTOTYPE, throwaway: see `src/audio/loop_spike.rs`.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    khz_player::loop_spike::run(a[1].as_ref(), a[2].as_ref());
}
