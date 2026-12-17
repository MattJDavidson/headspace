use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=src/window.m");
    cc::Build::new().file("src/window.m").flag("-fobjc-arc").compile("window");
    println!("cargo:rerun-if-changed=src/accelerate.c");
    cc::Build::new().file("src/accelerate.c").compile("accelerate");
    println!("cargo:rerun-if-changed=src/trails.c");
    cc::Build::new().file("src/trails.c").flag("-ffp-contract=off").compile("trails");
    println!("cargo:rerun-if-changed=src/output.c");
    cc::Build::new().file("src/output.c").compile("output");
    for framework in
        ["Accelerate", "AppKit", "QuartzCore", "CoreGraphics", "CoreText", "ImageIO", "IOSurface", "AudioToolbox"]
    {
        println!("cargo:rustc-link-lib=framework={framework}");
    }

    // Embed ready-to-draw pixels. All skin and hit-map data stays on read-only
    // file-backed pages, shared by the renderer and hit testing.
    println!("cargo:rerun-if-changed=skin");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for entry in fs::read_dir("skin").expect("run ./scripts/fetch-skin.sh first") {
        let path = entry.unwrap().path();
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bmp")) {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap();
        let mut img = image::open(&path).unwrap().into_rgba8();
        for pixel in img.pixels_mut() {
            let [r, g, b, _] = pixel.0;
            let transparent = match name {
                "vid_bkgd" => [r, g, b] == [255, 255, 255],
                "head" => [r, g, b] == [255, 0, 0] || [r, g, b] == [255, 0, 255],
                _ => [r, g, b] == [255, 0, 255],
            };
            if transparent && !name.ends_with("_map") {
                pixel.0 = [0; 4];
            } else {
                pixel[3] = 255;
            }
        }
        let mut bytes = img.width().to_le_bytes().to_vec();
        bytes.extend(img.height().to_le_bytes());
        bytes.extend(img.as_raw());
        fs::write(out.join(format!("{name}.rgba")), bytes).unwrap();
    }
}
