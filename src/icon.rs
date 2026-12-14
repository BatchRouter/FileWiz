pub const SIZE: usize = 64;

/// A folded teal file folder on a dark tile.
pub fn pixels() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = ((x as f32 - 31.5).abs() - 18.0).max(0.0);
            let dy = ((y as f32 - 31.5).abs() - 18.0).max(0.0);
            let color = if dx.hypot(dy) > 13.5 {
                [0, 0, 0, 0]
            } else if (10..56).contains(&x) && (26..51).contains(&y) {
                if (15..30).contains(&x) && (31..34).contains(&y) {
                    [15, 68, 85, 255]
                } else {
                    [87, 222, 193, 255]
                }
            } else if (12..52).contains(&x) && (22..45).contains(&y) {
                [205, 235, 255, 255]
            } else if ((9..55).contains(&x) && (18..50).contains(&y))
                || ((9..28).contains(&x) && (13..20).contains(&y))
            {
                [105, 176, 245, 255]
            } else {
                [15, 28, 44, 255]
            };
            rgba.extend(color);
        }
    }
    rgba
}
