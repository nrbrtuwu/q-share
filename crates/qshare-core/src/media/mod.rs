//! ffprobe / ffmpeg wrappers and MP4 box inspection.

pub mod mp4;
pub mod probe;
pub mod tools;
pub mod transcode;

/// Hide the console window that would otherwise flash for each ffmpeg/ffprobe run.
pub(crate) fn no_window(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}
