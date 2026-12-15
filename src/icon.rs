pub const SIZE: usize = 64;

pub fn pixels() -> Vec<u8> {
    let pixels: &[u8; SIZE * SIZE * 4] = include_bytes!("../assets/filewiz.rgba");
    pixels.to_vec()
}
