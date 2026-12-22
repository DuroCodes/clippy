# clippy

tiny (~2.5 MB) video crop & trim tool

> [!WARNING]
> this tool requires [`ffmpeg`](https://ffmpeg.org) to be installed.

on linux, building also needs the alsa headers (`libasound2-dev` on debian/ubuntu, `alsa-lib-devel` on fedora).

## install

on macOS via [Homebrew](https://brew.sh) (compiles from source, installs `ffmpeg` and `Clippy.app`):

```sh
brew install durocodes/tap/clippy
```

## usage

```sh
cargo run --release -- path/to/video.mp4
```

or just drag & drop a video file onto the window.

## shortcuts

| Key                | Action                                             |
| ------------------ | -------------------------------------------------- |
| space              | play or pause                                      |
| ← / →              | step 1 frame (⇧ for 10 frames)                     |
| ⌘+ / ⌘− / ⌘0       | zoom in, out, or fit (scroll or right-drag to pan) |
| ⇧-drag             | keep the current crop aspect                       |
| alt-drag           | resize from center                                 |
| ⌘-drag             | disable snapping                                   |
| ⌘Z / ⇧⌘Z           | undo / redo crop                                   |
| esc / double-click | reset crop                                         |
| enter / ⌘e         | export                                             |
| ⌘o                 | open a video                                       |

export writes `name-clip.mp4` next to the original.
