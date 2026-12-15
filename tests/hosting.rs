use dspr::host::render_fixture;
use std::path::Path;

#[test]
fn unsupported_format_is_not_a_plugin_search() {
    let error = render_fixture(Path::new("test.clap"), &[1.0]).unwrap_err();
    assert_eq!((error.kind, error.exit), ("unsupported_format", 2));
}

#[cfg(not(all(feature = "hosting", target_os = "macos", target_arch = "aarch64")))]
#[test]
fn native_render_cannot_succeed_without_a_host() {
    for path in ["test.vst3", "test.component"] {
        let error = render_fixture(Path::new(path), &[1.0]).unwrap_err();
        assert_eq!((error.kind, error.exit), ("no_host", 2));
    }
}

#[test]
fn measurement_excludes_startup_and_tail_without_a_second_trim() {
    let mut render = dspr::host::Render {
        requested_db: 0.0,
        readback_db: 0.0,
        channels: [vec![9.0, 1.0, 2.0, 8.0], vec![9.0, 3.0, 4.0, 8.0]],
        latency_frames: 37,
        removed_frames: 37,
        tail_frames: 1,
    };
    assert_eq!(render.window(1..3).unwrap(), [&[1.0, 2.0][..], &[3.0, 4.0]]);
    assert_eq!(render.window(1..4).unwrap_err().exit, 2);
    render.channels[1].pop();
    let error = render.window(1..3).unwrap_err();
    assert_eq!((error.kind, error.exit), ("unavailable_window", 2));
    render.removed_frames = 0;
    assert_eq!(render.window(1..2).unwrap_err().exit, 2);
}
