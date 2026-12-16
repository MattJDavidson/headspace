//! The original Headspace bitmaps, decoded with their colour keys applied.
//! Run scripts/fetch-skin.sh before building.

macro_rules! bmp {
    ($name:literal) => {
        Bitmap::new(include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".rgba")))
    };
}

#[derive(Clone, Copy)]
pub struct Bitmap {
    pub pixels: &'static [u8],
    pub w: usize,
    pub h: usize,
}

impl Bitmap {
    fn new(bytes: &'static [u8]) -> Self {
        let w = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        let h = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        assert_eq!(bytes.len(), 8 + 4 * w * h);
        Self { pixels: &bytes[8..], w, h }
    }

    fn index(self, x: f32, y: f32) -> Option<usize> {
        (x >= 0.0 && y >= 0.0 && x < self.w as f32 && y < self.h as f32).then(|| (y as usize * self.w + x as usize) * 4)
    }

    pub fn opaque(self, x: f32, y: f32) -> bool {
        self.index(x, y).is_some_and(|i| self.pixels[i + 3] != 0)
    }
}

pub struct Button {
    pub normal: Bitmap,
    pub hover: Bitmap,
    pub down: Bitmap,
}

/// Several buttons drawn from shared images, told apart by a colour map.
pub struct Group {
    pub base: Bitmap,
    pub map: Bitmap,
    pub colors: &'static [[u8; 3]],
    pub states: [Bitmap; 3],
}

impl Group {
    fn new([base, hover, down, disabled]: [Bitmap; 4], map: Bitmap, colors: &'static [[u8; 3]]) -> Self {
        Self { base, map, colors, states: [hover, down, disabled] }
    }

    pub fn element_at(&self, x: f32, y: f32) -> Option<usize> {
        let i = self.map.index(x, y)?;
        self.colors.iter().position(|c| *c == self.map.pixels[i..i + 3])
    }
}

pub struct Skin {
    pub head: Bitmap,
    pub screen: Bitmap,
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
        Button { normal: bmp!($n), hover: bmp!($h), down: bmp!($d) }
    };
}

impl Skin {
    pub fn load() -> Self {
        Self {
            screen: bmp!("vid_bkgd"),
            head: bmp!("head"),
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
                &[[0xFF, 0x00, 0x33], [0xFF, 0xFF, 0x00], [0x00, 0xFF, 0x00], [0x00, 0xFF, 0xFF], [0x00, 0x00, 0xFF]],
            ),
            pause: button!("pause_01_default", "pause_02_rollover", "pause_03_down"),
            eq_button: button!("EQ_01_DF", "EQ_02_RV", "EQ_03_Dwn"),
            pl_button: button!("PL_01_DF", "PL_02_RV", "PL_03_Dwn"),
            theme_button: button!("themebutton_01_default", "themebutton_02_rollover", "themebutton_03_down"),
            seek_back: bmp!("progressbar"),
            seek_fore: bmp!("progressbar_foreground"),
            seek_thumb: button!("thumb_01_default", "thumb_02_rollover", "thumb_03_down"),
            viz_drop: bmp!("viz_drop"),
            viz_prev: button!("viz_drop_L_01_default", "viz_drop_L_02_rollover", "viz_drop_L_03_down"),
            viz_next: button!("viz_drop_R_01_default", "viz_drop_R_02_rollover", "viz_drop_R_03_down"),
            viz_close: button!("viz_drop_X_01_default", "viz_drop_X_02_rollover", "viz_drop_X_03_down"),
            left_ear: bmp!("left_ear"),
            left_top: bmp!("left_drawer_top"),
            left_bottom: bmp!("left_drawer_bottom"),
            left_edge: bmp!("left_drawer_right"),
            right_ear: bmp!("right_ear"),
            right_top: bmp!("right_drawer_top"),
            right_bottom: bmp!("right_drawer_bottom"),
            right_edge: bmp!("right_drawer_left"),
            drawer_left: bmp!("drawer_bkgrnd_left"),
            drawer_top: bmp!("drawer_bkgrnd_top"),
            drawer_bottom: bmp!("drawer_bkgrnd_bottom"),
            drawer_right: bmp!("drawer_bkgrnd_right"),
            eq_open: button!("L_drwr_open_01_default", "L_drwr_open_02_rollover", "L_drwr_open_03_down"),
            eq_close: button!("L_drwr_close_01_default", "L_drwr_close_02_rollover", "L_drwr_close_03_down"),
            pl_open: button!("R_drwr_open_01_default", "R_drwr_open_02_rollover", "R_drwr_open_03_down"),
            pl_close: button!("R_drwr_close_01_default", "R_drwr_close_02_rollover", "R_drwr_close_03_down"),
            left_x: button!("left_X_01_default", "left_X_02_rollover", "left_X_01_default"),
            right_x: button!("right_X_01_default", "right_X_02_rollover", "right_X_01_default"),
            h_track: bmp!("horizontal_slider"),
            h_thumb: bmp!("horizontal_thumb"),
            v_track: bmp!("vertical_slider"),
            v_thumb: bmp!("vertical_thumb"),
        }
    }
}
