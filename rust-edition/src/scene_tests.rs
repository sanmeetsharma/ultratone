use super::*;
use crate::{
    playback::Artwork,
    timing::{sample_lyrics, Position},
};
use std::{path::PathBuf, sync::Arc};
use windows::Win32::{Foundation::RECT, Graphics::Gdi::*};

#[test]
fn old_timeline_preferences_survive_and_removed_presets_open_record() {
    assert_eq!(saved_template(5), TIMELINE);
    assert_eq!(saved_template(6), CONSTELLATION);
    for obsolete in [0, 1, 2, 3, 4, 7, usize::MAX] {
        assert_eq!(saved_template(obsolete), 0);
    }
    assert_eq!(TEMPLATES.map(|(id, _, _)| id), [0, TIMELINE, CONSTELLATION]);
}

#[test]
fn all_templates_draw_moving_frames_after_twelve_seconds() {
    const W: usize = 1280;
    const H: usize = 720;
    let outputs = std::env::var_os("ULTRATONE_QA_IMAGES").map(PathBuf::from);
    let mut bits = std::ptr::null_mut();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: W as i32,
            biHeight: -(H as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let dc = unsafe { CreateCompatibleDC(None) };
    let bitmap =
        unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }.unwrap();
    let old = unsafe { SelectObject(dc, bitmap.into()) };
    let mut painter = Painter::for_dc(
        dc,
        &RECT {
            left: 0,
            top: 0,
            right: W as i32,
            bottom: H as i32,
        },
    )
    .unwrap();
    let track = Track {
        id: "sample".into(),
        row: Row {
            title: "Still Current".into(),
            artist: "Ultratone Sessions".into(),
        },
        album: "Low Light".into(),
        duration: 16.,
        position: Position {
            playing: true,
            ..Default::default()
        },
        spotify: false,
        art: Some(Arc::new(
            Artwork::decode(include_bytes!("../assets/still-current.webp")).unwrap(),
        )),
        canvas_url: None,
    };
    let lyrics = sample_lyrics();
    let line_lyrics = crate::timing::lrc("[00:12.00]When the morning finds the shore\n[00:16.00]");
    let rows = [Row {
        title: "Glass Signal".into(),
        artist: "Ultratone Sessions".into(),
    }];
    let empty = Lyrics::default();
    let base = Frame {
        width: W as f32,
        height: H as f32,
        time: 0.0,
        motion: 0.0,
        disc_angle: 0.0,
        edge_phase: 0.0,
        signal: Signal::default(),
        track: Some(&track),
        lyrics: &empty,
        queued: &rows,
        queue_note: "",
        recently_played: false,
        overlay_opacity: 0.0,
        always_show_queue: false,
        loading: false,
        offline: false,
        thumbnails: &[],
        queue_thumbnails: &[],
        wallpaper: Wallpaper::default(),
        wallpaper_frame: None,
        custom_image: None,
    };
    let mut capture = |frame: &Frame, template| {
        painter.begin([0.022, 0.018, 0.035]);
        draw(&mut painter, frame, template);
        painter.end().unwrap();
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(bits.cast::<u8>(), W * H * 4).to_vec()
        }
    };
    for (index, &(template, name, _)) in TEMPLATES.iter().enumerate() {
        let mut previous = Vec::new();
        for t in [12.2_f32, 13.45] {
            let frame = Frame {
                time: t.into(),
                motion: t,
                disc_angle: t * 0.34,
                signal: Signal::sample(t),
                lyrics: if index == 0 { &line_lyrics } else { &lyrics },
                overlay_opacity: if t < 13.0 { 0.5 } else { 1.0 },
                ..base
            };
            let rgb: Vec<u8> = capture(&frame, template)
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect();
            if !previous.is_empty() {
                let changed = rgb
                    .iter()
                    .zip(&previous)
                    .filter(|(a, b)| a.abs_diff(**b) > 12)
                    .count();
                assert!(
                    changed > 1200,
                    "{name}: only {changed} color components changed between cues"
                );
                if index == 0 {
                    // Compare only the lyric area, clear of the spectrum and background motion.
                    let lyric_changes: usize = (H / 4..H * 2 / 5)
                        .map(|y| {
                            let row = y * W * 3;
                            let area = row + W * 7 / 20 * 3;
                            rgb[row..area]
                                .iter()
                                .zip(&previous[row..area])
                                .filter(|(a, b)| a.abs_diff(**b) > 24)
                                .count()
                        })
                        .sum();
                    assert!(lyric_changes > 250, "Estimated words did not animate");
                }
                if let Some(folder) = &outputs {
                    std::fs::create_dir_all(folder).unwrap();
                    image::save_buffer(
                        folder.join(format!("template-{}.png", index + 1)),
                        &rgb,
                        W as u32,
                        H as u32,
                        image::ColorType::Rgb8,
                    )
                    .unwrap();
                }
            }
            previous = rgb;
        }

        let [idle, fading, shown] = [0.0, 0.5, 1.0].map(|overlay_opacity| {
            capture(
                &Frame {
                    overlay_opacity,
                    ..base
                },
                template,
            )
        });
        let center_x = ((if template == 0 { 0.23 } else { 0.5 }) * W as f32) as usize;
        let center_y = ((if template == 0 { 0.32 } else { 0.22 }) * H as f32) as usize;
        for (top, bottom) in [
            (center_y - 16, center_y + 17),
            (center_y + 29, center_y + 45),
        ] {
            let distance = |image: &[u8]| -> u64 {
                (top..bottom)
                    .map(|y| {
                        let start = (y * W + center_x - 145) * 4;
                        let end = (y * W + center_x + 145) * 4;
                        idle[start..end]
                            .iter()
                            .zip(&image[start..end])
                            .map(|(a, b)| u64::from(a.abs_diff(*b)))
                            .sum::<u64>()
                    })
                    .sum()
            };
            let partial = distance(&fading);
            let full = distance(&shown);
            assert!(
                partial > 2000 && partial < full,
                "{name}: missing title or lyrics notice fade"
            );
        }
    }

    let currents_frames = crate::wallpaper_video::test_frames();
    let poster_bytes = capture(
        &Frame {
            wallpaper: Wallpaper::Currents,
            wallpaper_frame: None,
            ..base
        },
        0,
    );
    let video_one = capture(
        &Frame {
            wallpaper: Wallpaper::Currents,
            wallpaper_frame: Some(&currents_frames[0]),
            lyrics: &line_lyrics,
            time: 12.2,
            ..base
        },
        0,
    );
    let video_two = capture(
        &Frame {
            wallpaper: Wallpaper::Currents,
            wallpaper_frame: Some(&currents_frames[1]),
            lyrics: &line_lyrics,
            time: 12.2,
            ..base
        },
        0,
    );
    let poster_brightness: u64 = poster_bytes.iter().map(|&b| u64::from(b)).sum();
    assert!(poster_brightness > 5_000_000, "Currents poster was blank");
    let frame_diff = video_one
        .iter()
        .zip(&video_two)
        .filter(|(a, b)| a.abs_diff(**b) > 12)
        .count();
    assert!(
        frame_diff > 10_000,
        "Currents video frames did not animate ({frame_diff} bytes changed)"
    );
    let custom_pic = Arc::new(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([20, 120, 240, 255]),
    ));
    let custom_pic_bytes = capture(
        &Frame {
            wallpaper: Wallpaper::Custom,
            custom_image: Some(&custom_pic),
            ..base
        },
        0,
    );
    let corner_px =
        &custom_pic_bytes[((H - 8) * W + (W - 8)) * 4..((H - 8) * W + (W - 8)) * 4 + 4];
    assert!(
        corner_px[0] > corner_px[2] + 60,
        "Custom still wallpaper did not render expected blue tint: {corner_px:?}"
    );
    let custom_video_one = capture(
        &Frame {
            wallpaper: Wallpaper::Custom,
            wallpaper_frame: Some(&currents_frames[0]),
            ..base
        },
        0,
    );
    let custom_video_two = capture(
        &Frame {
            wallpaper: Wallpaper::Custom,
            wallpaper_frame: Some(&currents_frames[1]),
            ..base
        },
        0,
    );
    let custom_video_diff = custom_video_one
        .iter()
        .zip(&custom_video_two)
        .filter(|(a, b)| a.abs_diff(**b) > 12)
        .count();
    assert!(
        custom_video_diff > 10_000,
        "Custom video wallpaper did not animate ({custom_video_diff} bytes changed)"
    );
    let [est_idle, est_fading, est_shown] = [0.0, 0.5, 1.0].map(|overlay_opacity| {
        capture(
            &Frame {
                time: 12.2,
                lyrics: &line_lyrics,
                overlay_opacity,
                ..base
            },
            0,
        )
    });
    let est_x = (0.199 * W as f32) as usize;
    let est_y = (0.242 * H as f32) as usize;
    let est_distance = |image: &[u8]| -> u64 {
        (est_y - 12..est_y + 12)
            .map(|y| {
                let start = (y * W + est_x - 80) * 4;
                let end = (y * W + est_x + 80) * 4;
                est_idle[start..end]
                    .iter()
                    .zip(&image[start..end])
                    .map(|(a, b)| u64::from(a.abs_diff(*b)))
                    .sum::<u64>()
            })
            .sum()
    };
    let est_partial = est_distance(&est_fading);
    let est_full = est_distance(&est_shown);
    assert!(
        est_partial > 500 && est_partial < est_full,
        "Estimated word timing notice did not fade with overlay_opacity (partial={est_partial}, full={est_full})"
    );
    let timeline_lrc_a = capture(
        &Frame {
            time: 12.2,
            motion: 12.2,
            lyrics: &line_lyrics,
            ..base
        },
        TIMELINE,
    );
    let timeline_lrc_b = capture(
        &Frame {
            time: 13.8,
            motion: 13.8,
            lyrics: &line_lyrics,
            ..base
        },
        TIMELINE,
    );
    let timeline_lrc_diff = timeline_lrc_a
        .iter()
        .zip(&timeline_lrc_b)
        .filter(|(a, b)| a.abs_diff(**b) > 12)
        .count();
    assert!(
        timeline_lrc_diff > 4_000,
        "Timeline did not animate LRCLIB estimated word timing ({timeline_lrc_diff} bytes changed)"
    );
    let multi_line = crate::timing::lrc_with_duration(
        concat!(
            "[00:08.00]<00:08.00>Baby <00:08.60>Ah\n",
            "[00:10.00]<00:10.00>You <00:10.35>Talking <00:10.80>Money <00:11.20>Need <00:11.55>A <00:11.95>Hearing <00:12.40>Aid\n",
            "[00:13.20]<00:13.20>You <00:13.55>Talking <00:13.95>'bout <00:14.35>Me <00:14.70>I <00:15.00>Don't <00:15.35>See <00:15.70>The <00:16.10>Shade\n",
        ),
        20.0,
    );
    let t6_a = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 11.6,
            motion: 11.6,
            lyrics: &multi_line,
            ..base
        },
        TIMELINE,
    );
    let t6_b = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 12.45,
            motion: 12.45,
            lyrics: &multi_line,
            ..base
        },
        TIMELINE,
    );
    let t6_diff = t6_a
        .iter()
        .zip(&t6_b)
        .filter(|(a, b)| a.abs_diff(**b) > 12)
        .count();
    assert!(
        t6_diff > 4_000,
        "Multi-line Template 6 Timeline did not animate ({t6_diff} bytes changed)"
    );
    if let Some(folder) = &outputs {
        std::fs::create_dir_all(folder).unwrap();
        let save_bgra = |name: &str, buf: &[u8]| {
            let rgb: Vec<u8> = buf.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
            image::save_buffer(
                folder.join(name),
                &rgb,
                W as u32,
                H as u32,
                image::ColorType::Rgb8,
            )
            .unwrap();
        };
        save_bgra("template-1-currents.png", &video_two);
        save_bgra("template-6-preview.png", &t6_a);

        let record_liquid = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                lyrics: &lyrics,
                time: 8.85,
                motion: 8.85,
                disc_angle: 8.85 * 0.34,
                signal: Signal::sample(8.85),
                ..base
            },
            RECORD,
        );
        save_bgra("template-1-liquid.png", &record_liquid);

        let constellation_frame = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: 10.80,
                motion: 10.80,
                edge_phase: 0.16,
                signal: Signal {
                    bass: 0.86,
                    ..Signal::sample(10.80)
                },
                lyrics: &lyrics,
                ..base
            },
            CONSTELLATION,
        );
        save_bgra("template-3-constellation.png", &constellation_frame);

        let constellation_returned = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: 11.40,
                motion: 11.40,
                edge_phase: 0.16,
                signal: Signal {
                    bass: 0.25,
                    ..Signal::sample(11.40)
                },
                lyrics: &lyrics,
                ..base
            },
            CONSTELLATION,
        );
        save_bgra("template-3-returned.png", &constellation_returned);

        let constellation_shifted = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: 10.75,
                motion: 10.75,
                edge_phase: 0.66,
                signal: Signal {
                    bass: 0.90,
                    ..Signal::sample(10.75)
                },
                lyrics: &lyrics,
                ..base
            },
            CONSTELLATION,
        );
        save_bgra("template-3-bass-edge.png", &constellation_shifted);

        for (style, tag) in [(TIMELINE, "template-6"), (CONSTELLATION, "template-3")] {
            let slow_rush = capture(
                &Frame {
                    wallpaper: Wallpaper::SlowRush,
                    time: 11.6,
                    motion: 11.6,
                    edge_phase: 0.16,
                    signal: Signal::sample(11.6),
                    lyrics: &multi_line,
                    ..base
                },
                style,
            );
            save_bgra(&format!("{tag}-slowrush.png"), &slow_rush);
            let currents = capture(
                &Frame {
                    wallpaper: Wallpaper::Currents,
                    wallpaper_frame: Some(&currents_frames[1]),
                    time: 11.6,
                    motion: 11.6,
                    edge_phase: 0.16,
                    signal: Signal::sample(11.6),
                    lyrics: &multi_line,
                    ..base
                },
                style,
            );
            save_bgra(&format!("{tag}-currents.png"), &currents);
            let custom = capture(
                &Frame {
                    wallpaper: Wallpaper::Custom,
                    custom_image: Some(&custom_pic),
                    time: 11.6,
                    motion: 11.6,
                    edge_phase: 0.16,
                    signal: Signal::sample(11.6),
                    lyrics: &multi_line,
                    ..base
                },
                style,
            );
            save_bgra(&format!("{tag}-custom.png"), &custom);
        }

        let gap_hold_lyrics = crate::timing::lrc_with_duration(
            "[00:01.00]<00:01.00>Hold <00:01.60>light<00:02.00>\n[00:06.00]<00:06.00>Next<00:07.00>",
            10.0,
        );
        let hold_frame = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: 4.50,
                motion: 4.50,
                edge_phase: 0.16,
                signal: Signal::default(),
                lyrics: &gap_hold_lyrics,
                ..base
            },
            CONSTELLATION,
        );
        save_bgra("template-3-last-word-hold.png", &hold_frame);

        let tl_quiet = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: 11.6,
                motion: 11.6,
                signal: Signal::default(),
                lyrics: &multi_line,
                ..base
            },
            TIMELINE,
        );
        save_bgra("template-6-quiet-glow.png", &tl_quiet);
        let tl_loud = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: 11.6,
                motion: 11.6,
                signal: Signal {
                    bass: 0.95,
                    treble: 0.85,
                    activity: 0.92,
                    ..Signal::sample(11.6)
                },
                lyrics: &multi_line,
                ..base
            },
            TIMELINE,
        );
        save_bgra("template-6-loud-glow.png", &tl_loud);

        let edge_corner = capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: 10.80,
                motion: 10.80,
                edge_phase: 0.32,
                signal: Signal {
                    bass: 0.90,
                    ..Signal::sample(10.80)
                },
                lyrics: &lyrics,
                ..base
            },
            CONSTELLATION,
        );
        save_bgra("template-3-corner-edge.png", &edge_corner);
    }

    let corner_lit = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 10.80,
            motion: 10.80,
            edge_phase: 0.32,
            signal: Signal {
                bass: 0.90,
                ..Signal::default()
            },
            lyrics: &lyrics,
            ..base
        },
        CONSTELLATION,
    );
    let tr_px = &corner_lit[(2 * W + (W - 3)) * 4..(2 * W + (W - 3)) * 4 + 4];
    let corner_luma = u16::from(tr_px[0]) + u16::from(tr_px[1]) + u16::from(tr_px[2]);
    assert!(
        corner_luma > 300,
        "Constellation edge glow curved inside the top-right corner instead of following the edge (rgb={tr_px:?})"
    );

    let gap_hold_lyrics = crate::timing::lrc_with_duration(
        "[00:01.00]<00:01.00>Hold <00:01.60>light<00:02.00>\n[00:06.00]<00:06.00>Next<00:07.00>",
        10.0,
    );
    let [end_of_word, mid_gap_hold, next_sentence] = [2.15_f64, 4.50, 6.40].map(|t| {
        capture(
            &Frame {
                wallpaper: Wallpaper::LiquidGlass,
                time: t,
                motion: 4.50,
                edge_phase: 0.16,
                signal: Signal::default(),
                lyrics: &gap_hold_lyrics,
                ..base
            },
            CONSTELLATION,
        )
    });
    let lum_sum = |img: &[u8]| -> u64 {
        (H / 4..H * 3 / 4)
            .map(|y| {
                let row = y * W * 4;
                (0..W)
                    .map(|x| {
                        let i = row + x * 4;
                        u64::from(img[i]) + u64::from(img[i + 1]) + u64::from(img[i + 2])
                    })
                    .sum::<u64>()
            })
            .sum()
    };
    let word_lum = lum_sum(&end_of_word);
    let hold_lum = lum_sum(&mid_gap_hold);
    assert!(
        hold_lum * 100 >= word_lum * 94,
        "Constellation last word of sentence dimmed too early during gap (end={word_lum}, hold={hold_lum})"
    );
    let next_diff: usize = mid_gap_hold
        .iter()
        .zip(&next_sentence)
        .filter(|(a, b)| a.abs_diff(**b) > 16)
        .count();
    assert!(
        next_diff > 8_000,
        "Constellation did not transition when the next sentence began ({next_diff} bytes changed)"
    );

    let tl_quiet = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 11.6,
            motion: 11.6,
            signal: Signal::default(),
            lyrics: &multi_line,
            ..base
        },
        TIMELINE,
    );
    let tl_loud = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 11.6,
            motion: 11.6,
            signal: Signal {
                bass: 0.95,
                treble: 0.85,
                activity: 0.92,
                ..Signal::sample(11.6)
            },
            lyrics: &multi_line,
            ..base
        },
        TIMELINE,
    );
    let circle_zone_lum = |img: &[u8]| -> u64 {
        (H * 38 / 100..H * 64 / 100)
            .map(|y| {
                let row = y * W * 4;
                (W * 40 / 100..W * 60 / 100)
                    .map(|x| {
                        let i = row + x * 4;
                        u64::from(img[i]) + u64::from(img[i + 1]) + u64::from(img[i + 2])
                    })
                    .sum::<u64>()
            })
            .sum()
    };
    let quiet_lum = circle_zone_lum(&tl_quiet);
    let loud_lum = circle_zone_lum(&tl_loud);
    assert!(
        loud_lum > quiet_lum + 80_000,
        "Timeline playhead circle glow did not brighten strongly with music (quiet={quiet_lum}, loud={loud_lum})"
    );

    for (style, name) in [(TIMELINE, "Timeline"), (CONSTELLATION, "Constellation")] {
        let slow_a = capture(
            &Frame {
                wallpaper: Wallpaper::SlowRush,
                time: 11.6,
                motion: 8.0,
                edge_phase: 0.16,
                lyrics: &multi_line,
                ..base
            },
            style,
        );
        let slow_b = capture(
            &Frame {
                wallpaper: Wallpaper::SlowRush,
                time: 11.6,
                motion: 10.5,
                edge_phase: 0.16,
                lyrics: &multi_line,
                ..base
            },
            style,
        );
        let slow_diff = slow_a
            .iter()
            .zip(&slow_b)
            .filter(|(a, b)| a.abs_diff(**b) > 8)
            .count();
        assert!(
            slow_diff > 10_000,
            "{name}: Slow Rush wallpaper did not animate ({slow_diff} bytes changed)"
        );

        let cur_a = capture(
            &Frame {
                wallpaper: Wallpaper::Currents,
                wallpaper_frame: Some(&currents_frames[0]),
                time: 11.6,
                motion: 11.6,
                edge_phase: 0.16,
                lyrics: &multi_line,
                ..base
            },
            style,
        );
        let cur_b = capture(
            &Frame {
                wallpaper: Wallpaper::Currents,
                wallpaper_frame: Some(&currents_frames[1]),
                time: 11.6,
                motion: 11.6,
                edge_phase: 0.16,
                lyrics: &multi_line,
                ..base
            },
            style,
        );
        let cur_diff = cur_a
            .iter()
            .zip(&cur_b)
            .filter(|(a, b)| a.abs_diff(**b) > 12)
            .count();
        assert!(
            cur_diff > 10_000,
            "{name}: Currents video wallpaper did not animate ({cur_diff} bytes changed)"
        );

        let custom_pic_frame = capture(
            &Frame {
                wallpaper: Wallpaper::Custom,
                custom_image: Some(&custom_pic),
                time: 11.6,
                motion: 11.6,
                edge_phase: 0.16,
                lyrics: &multi_line,
                ..base
            },
            style,
        );
        let custom_corner = &custom_pic_frame
            [((H - 24) * W + (W - 24)) * 4..((H - 24) * W + (W - 24)) * 4 + 4];
        assert!(
            custom_corner[0] > custom_corner[2] + 40,
            "{name}: Custom picture wallpaper did not show blue tint: {custom_corner:?}"
        );
    }

    let edge_top = capture(
        &Frame {
            time: 10.75,
            motion: 10.75,
            edge_phase: 0.16,
            signal: Signal {
                bass: 0.88,
                ..Signal::default()
            },
            lyrics: &lyrics,
            ..base
        },
        CONSTELLATION,
    );
    let edge_bottom = capture(
        &Frame {
            time: 10.75,
            motion: 10.75,
            edge_phase: 0.66,
            signal: Signal {
                bass: 0.88,
                ..Signal::default()
            },
            lyrics: &lyrics,
            ..base
        },
        CONSTELLATION,
    );
    let top_row_diff: u64 = (0..24)
        .map(|y| {
            let row = y * W * 4;
            (row + W * 3 / 8 * 4..row + W * 5 / 8 * 4)
                .map(|idx| u64::from(edge_top[idx].abs_diff(edge_bottom[idx])))
                .sum::<u64>()
        })
        .sum();
    let bot_row_diff: u64 = (H - 24..H)
        .map(|y| {
            let row = y * W * 4;
            (row + W * 3 / 8 * 4..row + W * 5 / 8 * 4)
                .map(|idx| u64::from(edge_top[idx].abs_diff(edge_bottom[idx])))
                .sum::<u64>()
        })
        .sum();
    assert!(
        top_row_diff > 5_000 && bot_row_diff > 5_000,
        "Quarter-edge glow did not move smoothly across opposite perimeter edges (top={top_row_diff}, bot={bot_row_diff})"
    );

    let constellation_a = capture(
        &Frame {
            time: 10.75,
            motion: 10.75,
            lyrics: &multi_line,
            ..base
        },
        CONSTELLATION,
    );
    let constellation_b = capture(
        &Frame {
            time: 12.10,
            motion: 12.10,
            lyrics: &multi_line,
            ..base
        },
        CONSTELLATION,
    );
    let constellation_diff = constellation_a
        .iter()
        .zip(&constellation_b)
        .filter(|(a, b)| a.abs_diff(**b) > 12)
        .count();
    assert!(
        constellation_diff > 4_000,
        "Constellation did not animate across words ({constellation_diff} bytes changed)"
    );

    let [glare_peak, glare_returned] = [10.80_f64, 11.40].map(|t| {
        capture(
            &Frame {
                time: t,
                motion: 10.80,
                edge_phase: 0.16,
                signal: Signal::default(),
                lyrics: &lyrics,
                ..base
            },
            CONSTELLATION,
        )
    });
    let expanded_glare_pixels: usize = (H / 4..H * 3 / 4)
        .map(|y| {
            let row = y * W * 4;
            (0..W)
                .filter(|x| {
                    let i = row + x * 4;
                    let peak = glare_peak[i].max(glare_peak[i + 1]).max(glare_peak[i + 2]);
                    let ret = glare_returned[i]
                        .max(glare_returned[i + 1])
                        .max(glare_returned[i + 2]);
                    peak > ret.saturating_add(24)
                })
                .count()
        })
        .sum();
    assert!(
        expanded_glare_pixels > 400,
        "Constellation + glare did not expand and return (glare_pixels={expanded_glare_pixels})"
    );

    let liquid_a = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 8.85,
            motion: 1.0,
            lyrics: &lyrics,
            ..base
        },
        RECORD,
    );
    let liquid_b = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 8.85,
            motion: 5.5,
            lyrics: &lyrics,
            ..base
        },
        RECORD,
    );
    let liquid_diff = liquid_a
        .iter()
        .zip(&liquid_b)
        .filter(|(a, b)| a.abs_diff(**b) > 8)
        .count();
    assert!(
        liquid_diff > 4_000,
        "Liquid Glass wallpaper did not animate ({liquid_diff} bytes changed)"
    );

    let gap_lyrics = crate::timing::lrc_with_duration(
        "[00:01.00]<00:01.00>Follow <00:01.40>the <00:01.80>light<00:02.00>\n[00:09.00]<00:09.00>Again<00:10.00>",
        12.0,
    );
    let [rec_hold, rec_mid_fade, rec_gone] = [2.1_f64, 3.07, 4.0].map(|t| {
        capture(
            &Frame {
                time: t,
                motion: 1.0,
                signal: Signal::default(),
                lyrics: &gap_lyrics,
                ..base
            },
            RECORD,
        )
    });
    let lyric_box_diff = |img: &[u8]| -> u64 {
        (H / 5..H * 2 / 5)
            .map(|y| {
                let row = y * W * 4;
                (row..row + W * 2 / 5 * 4)
                    .map(|idx| u64::from(rec_gone[idx].abs_diff(img[idx])))
                    .sum::<u64>()
            })
            .sum()
    };
    let full_dist = lyric_box_diff(&rec_hold);
    let mid_dist = lyric_box_diff(&rec_mid_fade);
    assert!(
        mid_dist > 1_000 && mid_dist < full_dist,
        "Record lyrics did not slowly fade during sentence gap (mid={mid_dist}, full={full_dist})"
    );

    // Timeline edge glow reacts ONLY to bass (not treble or general activity).
    let tl_edge_quiet = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 11.6,
            motion: 11.6,
            edge_phase: 0.16,
            signal: Signal::default(),
            lyrics: &multi_line,
            ..base
        },
        TIMELINE,
    );
    let tl_edge_treble = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 11.6,
            motion: 11.6,
            edge_phase: 0.16,
            signal: Signal {
                bass: 0.0,
                treble: 0.95,
                activity: 0.95,
                bins: [0.6; crate::capture::BINS],
            },
            lyrics: &multi_line,
            ..base
        },
        TIMELINE,
    );
    let tl_edge_bass = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 11.6,
            motion: 11.6,
            edge_phase: 0.16,
            signal: Signal {
                bass: 0.92,
                treble: 0.0,
                activity: 0.0,
                bins: [0.0; crate::capture::BINS],
            },
            lyrics: &multi_line,
            ..base
        },
        TIMELINE,
    );
    let top_border_diff = |a: &[u8], b: &[u8]| -> u64 {
        (0..16)
            .map(|y| {
                let row = y * W * 4;
                (row + W / 4 * 4..row + W * 3 / 4 * 4)
                    .map(|idx| u64::from(a[idx].abs_diff(b[idx])))
                    .sum::<u64>()
            })
            .sum()
    };
    let treble_border = top_border_diff(&tl_edge_quiet, &tl_edge_treble);
    let bass_border = top_border_diff(&tl_edge_quiet, &tl_edge_bass);
    assert_eq!(
        treble_border, 0,
        "Timeline edge glow leaked high frequencies / treble (diff={treble_border})"
    );
    assert!(
        bass_border > 6_000,
        "Timeline edge glow did not react to bass (diff={bass_border})"
    );

    // Timeline & Constellation instrumental gap + pure instrumental track visualizers.
    let long_gap = crate::timing::lrc_with_duration(
        "[00:01.00]<00:01.00>Slow <00:01.50>light<00:02.00>\n[00:14.00]<00:14.00>Return<00:15.00>",
        20.0,
    );
    let tl_wave_morph = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 4.10,
            motion: 4.10,
            signal: Signal {
                bass: 0.78,
                ..Signal::sample(4.10)
            },
            lyrics: &long_gap,
            ..base
        },
        TIMELINE,
    );
    let tl_wave_a = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 8.00,
            motion: 8.00,
            signal: Signal {
                bass: 0.88,
                ..Signal::sample(8.00)
            },
            lyrics: &long_gap,
            ..base
        },
        TIMELINE,
    );
    let tl_wave_b = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 8.70,
            motion: 8.70,
            signal: Signal {
                bass: 0.90,
                ..Signal::sample(8.70)
            },
            lyrics: &long_gap,
            ..base
        },
        TIMELINE,
    );
    let wave_anim_diff = tl_wave_a
        .iter()
        .zip(&tl_wave_b)
        .filter(|(a, b)| a.abs_diff(**b) > 16)
        .count();
    assert!(
        wave_anim_diff > 4_000,
        "Timeline instrumental wave did not animate smoothly ({wave_anim_diff} bytes changed)"
    );

    let inst_const_a = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 5.0,
            motion: 5.0,
            edge_phase: 0.22,
            signal: Signal {
                bass: 0.86,
                ..Signal::sample(5.0)
            },
            lyrics: &empty,
            ..base
        },
        CONSTELLATION,
    );
    let inst_const_b = capture(
        &Frame {
            wallpaper: Wallpaper::LiquidGlass,
            time: 6.1,
            motion: 6.1,
            edge_phase: 0.34,
            signal: Signal {
                bass: 0.88,
                ..Signal::sample(6.1)
            },
            lyrics: &empty,
            ..base
        },
        CONSTELLATION,
    );
    let inst_const_diff = inst_const_a
        .iter()
        .zip(&inst_const_b)
        .filter(|(a, b)| a.abs_diff(**b) > 16)
        .count();
    assert!(
        inst_const_diff > 5_000,
        "Constellation pure instrumental mode did not animate ({inst_const_diff} bytes changed)"
    );

    // Permanent Record mini-disc + queue setting remains visible when overlay fades.
    let rec_hidden_queue = capture(
        &Frame {
            overlay_opacity: 0.0,
            always_show_queue: false,
            lyrics: &line_lyrics,
            ..base
        },
        RECORD,
    );
    let rec_pinned_queue = capture(
        &Frame {
            overlay_opacity: 0.0,
            always_show_queue: true,
            lyrics: &line_lyrics,
            ..base
        },
        RECORD,
    );
    let pinned_diff: usize = (H - 250..H)
        .map(|y| {
            let row = y * W * 4;
            (0..360)
                .filter(|x| {
                    let i = row + x * 4;
                    rec_hidden_queue[i].abs_diff(rec_pinned_queue[i]) > 16
                        || rec_hidden_queue[i + 1].abs_diff(rec_pinned_queue[i + 1]) > 16
                        || rec_hidden_queue[i + 2].abs_diff(rec_pinned_queue[i + 2]) > 16
                })
                .count()
        })
        .sum();
    assert!(
        pinned_diff > 4_000,
        "Permanent Record queue setting did not keep mini-disc and queue visible ({pinned_diff} pixels changed)"
    );

    if let Some(folder) = &outputs {
        std::fs::create_dir_all(folder).unwrap();
        let save_qa = |name: &str, bgra: &[u8]| {
            let rgb: Vec<u8> = bgra
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect();
            image::save_buffer(folder.join(name), &rgb, W as u32, H as u32, image::ColorType::Rgb8)
                .unwrap();
        };
        save_qa("timeline-wave-morph.png", &tl_wave_morph);
        save_qa("timeline-instrumental-wave.png", &tl_wave_a);
        save_qa("timeline-treble-ignored-edge.png", &tl_edge_treble);
        save_qa("timeline-bass-lit-edge.png", &tl_edge_bass);
        save_qa("constellation-no-lyrics.png", &inst_const_a);
        save_qa("record-pinned-queue.png", &rec_pinned_queue);
    }

    drop(painter);
    unsafe {
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
    }
}
