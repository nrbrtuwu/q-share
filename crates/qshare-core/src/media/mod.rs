//! ffprobe for table metadata, ffmpeg for table thumbnails.
//! Clips are shared as they are; nothing here touches the original files.

pub mod audio;
pub mod discord;
pub mod keyframes;
pub mod probe;
pub mod thumb;
pub mod tools;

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
