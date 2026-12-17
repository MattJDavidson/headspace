use std::{env, fs, path::PathBuf};

fn main() {
    let files = ["src/metadata.m", "src/storage.m"];
    for file in files {
        println!("cargo:rerun-if-changed={file}");
    }
    cc::Build::new().files(files).flag("-fobjc-arc").compile("host");
    println!("cargo:rerun-if-changed=src/window.m");
    cc::Build::new().file("src/window.m").flag("-fobjc-arc").opt_level(3).compile("window");
    let kernels = ["src/accelerate.c", "src/trails.c", "src/audio.c"];
    for file in kernels {
        println!("cargo:rerun-if-changed={file}");
    }
    // Keep the hot DSP and render loops vectorized in the size-optimized package.
    cc::Build::new().files(kernels).opt_level(3).flag("-ffp-contract=off").compile("kernels");
    for framework in [
        "Accelerate",
        "IOSurface",
        "AppKit",
        "QuartzCore",
        "CoreGraphics",
        "CoreText",
        "ImageIO",
        "AudioToolbox",
        "AVFoundation",
        "CoreMedia",
        "MediaPlayer",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }

    // One LZMA stream lets the compressor share repeated pixels between
    // button states. Generate offsets so no file names or index ship.
    println!("cargo:rerun-if-changed=skin");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut data = Vec::new();
    let mut original = Vec::new();
    let mut filters = Vec::new();
    let mut index = String::from("macro_rules! bmp {\n");
    let mut paths: Vec<_> =
        fs::read_dir("skin").expect("run ./scripts/fetch-skin.sh first").map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    for path in paths {
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bmp")) {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap();
        // Only shared control groups use a fourth (disabled) state.
        if name.contains("_04_") && !matches!(name, "play_controls_04_disabled" | "minimize_close_04_disabled") {
            continue;
        }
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
        let offset = data.len();
        original.extend_from_slice(img.as_raw());
        data.extend_from_slice(img.as_raw());
        // Subtract the previous row on tall gradients and the previous
        // pixel on the horizontal bar. The ears and bars also correlate
        // strongly across colour channels. All arithmetic is modulo 256.
        let stride = match name {
            "head" | "left_ear" | "right_ear" | "left_drawer_right" | "right_drawer_left" => img.width() as usize * 4,
            "progressbar" | "progressbar_foreground" => 4,
            _ => 0,
        };
        if stride != 0 {
            let green = name.ends_with("_ear") || name.starts_with("progressbar");
            let pixels = &mut data[offset..];
            if green {
                for p in pixels.as_chunks_mut::<4>().0 {
                    p[0] = p[0].wrapping_sub(p[1]);
                    p[2] = p[2].wrapping_sub(p[1]);
                }
            }
            for i in (stride..pixels.len()).rev() {
                pixels[i] = pixels[i].wrapping_sub(pixels[i - stride]);
            }
            filters.push((offset, data.len(), stride, green));
        }
        index.push_str(&format!(
            r#"("{name}") => {{ Bitmap {{ pixels: &pixels()[{offset}..{}], w: {}, h: {} }} }};"#,
            data.len(),
            img.width(),
            img.height()
        ));
    }
    index.push_str(&format!("}}\nconst PIXEL_BYTES: usize = {};\n", data.len()));
    index.push_str(&format!("const FILTERS: &[(usize, usize, usize, bool)] = &{filters:?};\n"));
    fs::write(out.join("skin.rs"), index).unwrap();
    let mut packed = vec![0; data.len()];
    // libcompression allocates its own temporary workspace for a null scratch buffer.
    let len = unsafe {
        compression_encode_buffer(
            packed.as_mut_ptr(),
            packed.len(),
            data.as_ptr(),
            data.len(),
            std::ptr::null_mut(),
            0x306,
        )
    };
    assert_ne!(len, 0, "could not compress skin");
    fs::write(out.join("skin.lzma"), &packed[..len]).unwrap();
    fs::write(out.join("skin.rgba"), original).unwrap(); // test reference
}

#[link(name = "compression")]
unsafe extern "C" {
    fn compression_encode_buffer(
        dst: *mut u8,
        capacity: usize,
        src: *const u8,
        len: usize,
        scratch: *mut u8,
        algorithm: u32,
    ) -> usize;
}
