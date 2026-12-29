# Third-party notices

## Data
- **TMDB.** This product uses the TMDB API but is not endorsed or certified by TMDB.
- **TVmaze.** Missing episode data is supplied by [TVmaze](https://www.tvmaze.com) under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
- **Tracker definitions** come from the [Prowlarr Indexers](https://github.com/Prowlarr/Indexers) project. They are not part of this repository or of the image, the app downloads them while running.

## Screenshots
The pictures in `docs/screenshots` show posters and stills supplied by TMDB. They come from the open films of the [Blender Foundation and Blender Studio](https://studio.blender.org/films/), from the Pioneer One series, and from *A Trip to the Moon* (1902). They belong to their authors and are not covered by the licence of Ransackarr.

## Programs in the image
- **ffprobe** from [FFmpeg](https://ffmpeg.org), under the [LGPL 2.1 or later](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html). It is built without changes from the Debian `ffmpeg` source package, the exact steps are in the `Dockerfile`. The source is available from [Debian](https://sources.debian.org/src/ffmpeg/).
- **Base image:** [distroless](https://github.com/GoogleContainerTools/distroless) `cc-debian13`, with packages from Debian.
- **Rust libraries:** listed with exact versions in `Cargo.lock`, all under licences compatible with GPL-3.0. `cargo tree --format "{p} {l}"` prints each one with its licence.

Plex, Jellyfin, Trakt, Prowlarr, Radarr, Sonarr and the torrent clients are trademarks or projects of their owners. Ransackarr is not affiliated with them.
