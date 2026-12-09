//! Writes an iced app's icon and launch screen for Android and iOS from one SVG mark and one
//! background colour, so an app declares them once instead of keeping a picture per density.
//!
//! Android, into a resource directory Gradle merges:
//! - `@mipmap/iced_icon`: the adaptive launcher icon, the mark on the colour, with a
//!   monochrome layer for themed icons.
//! - `@style/Theme.Iced.Launch`: the theme to start an activity with. Its starting window
//!   shows the mark on the colour: the splash screen on Android 12 and later, the window
//!   background before.
//! - `@color/iced_launch_background`: the colour.
//!
//! iOS, into an asset catalog:
//! - `AppIcon`, the mark on the colour.
//! - `LaunchBackground` and `LaunchIcon`, which `Info.plist` names in `UILaunchScreen` as
//!   `UIColorName` and `UIImageName`. iced covers its first window with them until the first
//!   frame is on screen.
use std::fs;
use std::io;
use std::path::Path;

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

/// The mark's diagonal in an adaptive icon, in dp of its 108 dp canvas: inside the 66 dp
/// circle every launcher mask keeps.
const ICON_DIAGONAL: f32 = 61.0;
/// The adaptive icon's canvas and the part of it a launcher shows, in dp.
const ICON_CANVAS: f32 = 108.0;
const ICON_SHOWN: f32 = 72.0;
/// The splash screen icon's canvas and the mark's diagonal in it, in dp: inside the 192 dp
/// circle Android 12 shows of an icon without a background.
const SPLASH_CANVAS: f32 = 288.0;
const SPLASH_DIAGONAL: f32 = 176.0;
/// The size iOS wants an app icon at; it makes the smaller ones.
const IOS_ICON: u32 = 1024;

/// Android's screen densities, as scales of 160 dpi.
const DENSITIES: [(&str, f32); 5] = [
    ("mdpi", 1.0),
    ("hdpi", 1.5),
    ("xhdpi", 2.0),
    ("xxhdpi", 3.0),
    ("xxxhdpi", 4.0),
];

/// An app's icon and launch screen.
#[derive(Debug, Clone, Copy)]
pub struct Launch<'a> {
    /// The mark, as SVG.
    pub icon: &'a [u8],
    /// The colour behind the mark, in sRGB: the app's background, so the launch screen hands
    /// over to the first frame without a change of colour.
    pub background: [u8; 3],
}

impl Launch<'_> {
    /// Writes the Android resources into `res`.
    pub fn write_android(&self, res: &Path) -> io::Result<()> {
        let mark = Mark::parse(self.icon)?;
        let colour = hex(self.background);
        let (mark_width, mark_height) = mark.fit(SPLASH_DIAGONAL);

        write(
            &res.join("values/iced_launch.xml"),
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="iced_launch_background">{colour}</color>
    <style name="Theme.Iced.Launch" parent="@android:style/Theme.Material.NoActionBar">
        <item name="android:windowBackground">@drawable/iced_launch_window</item>
    </style>
</resources>
"#
            ),
        )?;
        write(
            &res.join("values-v31/iced_launch.xml"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="Theme.Iced.Launch" parent="@android:style/Theme.Material.NoActionBar">
        <item name="android:windowBackground">@color/iced_launch_background</item>
        <item name="android:windowSplashScreenBackground">@color/iced_launch_background</item>
        <item name="android:windowSplashScreenAnimatedIcon">@drawable/iced_launch_icon</item>
    </style>
</resources>
"#,
        )?;
        write(
            &res.join("drawable/iced_launch_window.xml"),
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<layer-list xmlns:android="http://schemas.android.com/apk/res/android">
    <item android:drawable="@color/iced_launch_background" />
    <item
        android:drawable="@drawable/iced_launch_mark"
        android:gravity="center"
        android:width="{mark_width:.1}dp"
        android:height="{mark_height:.1}dp" />
</layer-list>
"#
            ),
        )?;
        write(
            &res.join("mipmap-anydpi-v26/iced_icon.xml"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/iced_launch_background" />
    <foreground android:drawable="@mipmap/iced_icon_foreground" />
    <monochrome android:drawable="@mipmap/iced_icon_monochrome" />
</adaptive-icon>
"#,
        )?;

        for (name, scale) in DENSITIES {
            let px = |dp: f32| (dp * scale).round() as u32;

            let foreground = mark.render(px(ICON_CANVAS), ICON_DIAGONAL * scale, None);
            png(
                &res.join(format!("mipmap-{name}/iced_icon_foreground.png")),
                &foreground,
            )?;
            png(
                &res.join(format!("mipmap-{name}/iced_icon_monochrome.png")),
                &monochrome(foreground),
            )?;

            let splash = mark.render(px(SPLASH_CANVAS), SPLASH_DIAGONAL * scale, None);
            png(
                &res.join(format!("drawable-{name}/iced_launch_icon.png")),
                &splash,
            )?;

            let alone = mark.render_alone(SPLASH_DIAGONAL * scale);
            png(
                &res.join(format!("drawable-{name}/iced_launch_mark.png")),
                &alone,
            )?;
        }
        Ok(())
    }

    /// Writes `AppIcon`, `LaunchBackground` and `LaunchIcon` into the asset catalog `catalog`
    /// (a directory ending in `.xcassets`).
    pub fn write_ios(&self, catalog: &Path) -> io::Result<()> {
        let mark = Mark::parse(self.icon)?;
        let [red, green, blue] = self.background;
        let info = r#""info": { "author": "iced_mobile", "version": 1 }"#;

        write(&catalog.join("Contents.json"), format!("{{ {info} }}\n"))?;

        // An app icon has no transparency; the store turns one with an alpha channel away.
        let diagonal = IOS_ICON as f32 * ICON_DIAGONAL / ICON_SHOWN;
        let icon = mark.render(IOS_ICON, diagonal, Some(self.background));
        opaque_png(&catalog.join("AppIcon.appiconset/icon-1024.png"), &icon)?;
        write(
            &catalog.join("AppIcon.appiconset/Contents.json"),
            format!(
                r#"{{
  "images": [
    {{ "filename": "icon-1024.png", "idiom": "universal", "platform": "ios", "size": "1024x1024" }}
  ],
  {info}
}}
"#
            ),
        )?;

        write(
            &catalog.join("LaunchBackground.colorset/Contents.json"),
            format!(
                r#"{{
  "colors": [
    {{
      "color": {{
        "color-space": "srgb",
        "components": {{ "alpha": "1.000", "red": "{red:#04X}", "green": "{green:#04X}", "blue": "{blue:#04X}" }}
      }},
      "idiom": "universal"
    }}
  ],
  {info}
}}
"#
            ),
        )?;

        let mut images = Vec::new();
        for scale in 1..=3 {
            let file = format!("launch-icon@{scale}x.png");
            let alone = mark.render_alone(SPLASH_DIAGONAL * scale as f32);
            png(&catalog.join("LaunchIcon.imageset").join(&file), &alone)?;
            images.push(format!(
                r#"    {{ "filename": "{file}", "idiom": "universal", "scale": "{scale}x" }}"#
            ));
        }
        write(
            &catalog.join("LaunchIcon.imageset/Contents.json"),
            format!(
                "{{\n  \"images\": [\n{}\n  ],\n  {info}\n}}\n",
                images.join(",\n")
            ),
        )
    }
}

/// A parsed mark.
struct Mark {
    tree: usvg::Tree,
}

impl Mark {
    fn parse(svg: &[u8]) -> io::Result<Self> {
        let tree =
            usvg::Tree::from_data(svg, &usvg::Options::default(), &usvg::Resolvers::default())
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(Self { tree })
    }

    /// The mark's width and height when its diagonal is `diagonal`.
    fn fit(&self, diagonal: f32) -> (f32, f32) {
        let size = self.tree.size();
        let scale = diagonal / size.width().hypot(size.height());
        (size.width() * scale, size.height() * scale)
    }

    /// The mark centred on a `side` square, its diagonal `diagonal` pixels, on `background`
    /// or on nothing.
    fn render(&self, side: u32, diagonal: f32, background: Option<[u8; 3]>) -> Pixmap {
        let mut pixmap = Pixmap::new(side, side).expect("Create icon pixmap");
        if let Some([red, green, blue]) = background {
            pixmap.fill(resvg::tiny_skia::Color::from_rgba8(red, green, blue, 255));
        }
        let (width, height) = self.fit(diagonal);
        let scale = width / self.tree.size().width();
        let transform = Transform::from_scale(scale, scale)
            .post_translate((side as f32 - width) / 2.0, (side as f32 - height) / 2.0);
        resvg::render(&self.tree, transform, &mut pixmap.as_mut());
        pixmap
    }

    /// The mark alone, its diagonal `diagonal` pixels.
    fn render_alone(&self, diagonal: f32) -> Pixmap {
        let (width, height) = self.fit(diagonal);
        let (width, height) = (width.round() as u32, height.round() as u32);
        let mut pixmap = Pixmap::new(width.max(1), height.max(1)).expect("Create mark pixmap");
        let scale = width as f32 / self.tree.size().width();
        let scale_y = height as f32 / self.tree.size().height();
        resvg::render(
            &self.tree,
            Transform::from_scale(scale, scale_y),
            &mut pixmap.as_mut(),
        );
        pixmap
    }
}

/// The mark as Android's themed icons want it: only coverage counts, so darker parts of the
/// mark cover more and its shapes stay apart in one colour.
fn monochrome(mut pixmap: Pixmap) -> Pixmap {
    for pixel in pixmap.pixels_mut() {
        let colour = pixel.demultiply();
        let luminance = (0.2126 * f32::from(colour.red())
            + 0.7152 * f32::from(colour.green())
            + 0.0722 * f32::from(colour.blue()))
            / 255.0;
        let alpha = (f32::from(colour.alpha()) * (1.0 - luminance)).round() as u8;
        *pixel = resvg::tiny_skia::ColorU8::from_rgba(255, 255, 255, alpha).premultiply();
    }
    pixmap
}

fn hex([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02X}{green:02X}{blue:02X}")
}

fn write(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)
}

fn png(path: &Path, pixmap: &Pixmap) -> io::Result<()> {
    let data = pixmap.encode_png().map_err(io::Error::other)?;
    write(path, data)
}

/// Writes `pixmap` as RGB, without the alpha channel.
fn opaque_png(path: &Path, pixmap: &Pixmap) -> io::Result<()> {
    let rgb: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let colour = pixel.demultiply();
            [colour.red(), colour.green(), colour.blue()]
        })
        .collect();
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, pixmap.width(), pixmap.height());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer.write_image_data(&rgb).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    write(path, data)
}
