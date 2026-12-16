//! The original Headspace bitmaps, decoded with their colour keys applied.
//! Run scripts/fetch-skin.sh before building.

use rune::Pixels;

const MAGENTA: [u8; 3] = [255, 0, 255];
const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];

macro_rules! bmp {
    ($name:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/skin/", $name, ".bmp")).as_slice()
    };
}

pub struct Bitmap {
    pub px: Pixels,
    pub w: usize,
    pub h: usize,
    alpha: Vec<bool>,
}

impl Bitmap {
    /// Whether the pixel at local coordinates is drawn.
    pub fn opaque(&self, x: f32, y: f32) -> bool {
        if x < 0.0 || y < 0.0 {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        x < self.w && y < self.h && self.alpha[y * self.w + x]
    }
}

fn decode(bytes: &[u8]) -> image::RgbaImage {
    image::load_from_memory_with_format(bytes, image::ImageFormat::Bmp)
        .expect("skin bitmap decodes")
        .to_rgba8()
}

fn upload(img: image::RgbaImage) -> Bitmap {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let alpha = img.pixels().map(|p| p[3] > 0).collect();
    Bitmap { px: Pixels::from_rgba(w as u32, h as u32, img.into_raw()), w, h, alpha }
}

fn keyed(bytes: &[u8], keys: &[[u8; 3]]) -> Bitmap {
    let mut img = decode(bytes);
    for p in img.pixels_mut() {
        if keys.iter().any(|k| p[0] == k[0] && p[1] == k[1] && p[2] == k[2]) {
            p[3] = 0;
        }
    }
    upload(img)
}

fn load(bytes: &[u8]) -> Bitmap {
    keyed(bytes, &[MAGENTA])
}

pub struct Button {
    pub normal: Bitmap,
    pub hover: Bitmap,
    pub down: Bitmap,
}

/// Several buttons drawn from shared images, told apart by a colour map.
pub struct Group {
    pub base: Bitmap,
    map: Vec<[u8; 3]>,
    colors: Vec<[u8; 3]>,
    /// Per element: hover, down and disabled images masked to that element.
    pub states: Vec<[Bitmap; 3]>,
    w: usize,
    h: usize,
}

impl Group {
    fn new(images: [&[u8]; 4], map: &[u8], colors: &[[u8; 3]]) -> Self {
        let map_img = decode(map);
        let (w, h) = (map_img.width() as usize, map_img.height() as usize);
        let map: Vec<[u8; 3]> = map_img.pixels().map(|p| [p[0], p[1], p[2]]).collect();
        let states = colors
            .iter()
            .map(|color| {
                let masked = |state: usize| {
                    let mut img = decode(images[state]);
                    for (p, m) in img.pixels_mut().zip(&map) {
                        if m != color {
                            p[3] = 0;
                        }
                    }
                    upload(img)
                };
                [masked(1), masked(2), masked(3)]
            })
            .collect();
        Self {
            base: load(images[0]),
            map,
            colors: colors.to_vec(),
            states,
            w,
            h,
        }
    }

    /// Which element sits under the local point.
    pub fn element_at(&self, x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || y < 0.0 || x >= self.w as f32 || y >= self.h as f32 {
            return None;
        }
        let px = self.map[y as usize * self.w + x as usize];
        self.colors.iter().position(|c| *c == px)
    }
}

pub struct Skin {
    pub head: Bitmap,
    /// The screen's shape: true where the visualization shows.
    pub screen_mask: Vec<bool>,
    pub screen_w: usize,
    pub screen_h: usize,
    pub window_buttons: Group,
    pub transport: Group,
    pub pause: Button,
    pub eq_button: Button,
    pub pl_button: Button,
    pub theme_button: Button,
    pub seek_back: Bitmap,
    pub seek_fore: Bitmap,
    pub seek_thumb: Button,
    pub viz_drop: Bitmap,
    pub viz_prev: Button,
    pub viz_next: Button,
    pub viz_close: Button,
    pub left_ear: Bitmap,
    pub left_top: Bitmap,
    pub left_bottom: Bitmap,
    pub left_edge: Bitmap,
    pub right_ear: Bitmap,
    pub right_top: Bitmap,
    pub right_bottom: Bitmap,
    pub right_edge: Bitmap,
    pub drawer_left: Bitmap,
    pub drawer_top: Bitmap,
    pub drawer_bottom: Bitmap,
    pub drawer_right: Bitmap,
    pub eq_open: Button,
    pub eq_close: Button,
    pub pl_open: Button,
    pub pl_close: Button,
    pub left_x: Button,
    pub right_x: Button,
    pub h_track: Bitmap,
    pub h_thumb: Bitmap,
    pub v_track: Bitmap,
    pub v_thumb: Bitmap,
}

macro_rules! button {
    ($n:literal, $h:literal, $d:literal) => {
        Button {
            normal: load(bmp!($n)),
            hover: load(bmp!($h)),
            down: load(bmp!($d)),
        }
    };
}

impl Skin {
    pub fn load() -> Self {
        let screen = decode(bmp!("vid_bkgd"));
        let screen_mask = screen.pixels().map(|p| [p[0], p[1], p[2]] != WHITE).collect();
        Self {
            screen_w: screen.width() as usize,
            screen_h: screen.height() as usize,
            head: keyed(bmp!("head"), &[RED, MAGENTA]),
            screen_mask,
            window_buttons: Group::new(
                [
                    bmp!("minimize_close_01_default"),
                    bmp!("minimize_close_02_rollover"),
                    bmp!("minimize_close_03_down"),
                    bmp!("minimize_close_04_disabled"),
                ],
                bmp!("minimize_close_map"),
                &[[0xFF, 0x00, 0xCC], [0xCC, 0x00, 0x66]],
            ),
            transport: Group::new(
                [
                    bmp!("play_controls_01_default"),
                    bmp!("play_controls_02_rollover"),
                    bmp!("play_controls_03_down"),
                    bmp!("play_controls_04_disabled"),
                ],
                bmp!("play_controls_map"),
                &[
                    [0xFF, 0x00, 0x33],
                    [0xFF, 0xFF, 0x00],
                    [0x00, 0xFF, 0x00],
                    [0x00, 0xFF, 0xFF],
                    [0x00, 0x00, 0xFF],
                ],
            ),
            pause: button!("pause_01_default", "pause_02_rollover", "pause_03_down"),
            eq_button: button!("EQ_01_DF", "EQ_02_RV", "EQ_03_Dwn"),
            pl_button: button!("PL_01_DF", "PL_02_RV", "PL_03_Dwn"),
            theme_button: button!("themebutton_01_default", "themebutton_02_rollover", "themebutton_03_down"),
            seek_back: load(bmp!("progressbar")),
            seek_fore: load(bmp!("progressbar_foreground")),
            seek_thumb: button!("thumb_01_default", "thumb_02_rollover", "thumb_03_down"),
            viz_drop: load(bmp!("viz_drop")),
            viz_prev: button!("viz_drop_L_01_default", "viz_drop_L_02_rollover", "viz_drop_L_03_down"),
            viz_next: button!("viz_drop_R_01_default", "viz_drop_R_02_rollover", "viz_drop_R_03_down"),
            viz_close: button!("viz_drop_X_01_default", "viz_drop_X_02_rollover", "viz_drop_X_03_down"),
            left_ear: load(bmp!("left_ear")),
            left_top: load(bmp!("left_drawer_top")),
            left_bottom: load(bmp!("left_drawer_bottom")),
            left_edge: load(bmp!("left_drawer_right")),
            right_ear: load(bmp!("right_ear")),
            right_top: load(bmp!("right_drawer_top")),
            right_bottom: load(bmp!("right_drawer_bottom")),
            right_edge: load(bmp!("right_drawer_left")),
            drawer_left: load(bmp!("drawer_bkgrnd_left")),
            drawer_top: load(bmp!("drawer_bkgrnd_top")),
            drawer_bottom: load(bmp!("drawer_bkgrnd_bottom")),
            drawer_right: load(bmp!("drawer_bkgrnd_right")),
            eq_open: button!("L_drwr_open_01_default", "L_drwr_open_02_rollover", "L_drwr_open_03_down"),
            eq_close: button!("L_drwr_close_01_default", "L_drwr_close_02_rollover", "L_drwr_close_03_down"),
            pl_open: button!("R_drwr_open_01_default", "R_drwr_open_02_rollover", "R_drwr_open_03_down"),
            pl_close: button!("R_drwr_close_01_default", "R_drwr_close_02_rollover", "R_drwr_close_03_down"),
            left_x: button!("left_X_01_default", "left_X_02_rollover", "left_X_01_default"),
            right_x: button!("right_X_01_default", "right_X_02_rollover", "right_X_01_default"),
            h_track: load(bmp!("horizontal_slider")),
            h_thumb: load(bmp!("horizontal_thumb")),
            v_track: load(bmp!("vertical_slider")),
            v_thumb: load(bmp!("vertical_thumb")),
        }
    }
}

