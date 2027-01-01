# Ransackarr

One app for movies and series in place of Prowlarr, Radarr and Sonarr. It searches your trackers, picks the best version, hands it to your torrent client and files the result into your library.

![Overview](docs/screenshots/overview.jpg)

> **This project is vibe coded.** The code, tests, translations and this text were written by AI — Anthropic's Claude (Claude Code) and Google's Antigravity. MJMProject decides what the app should do, gives the instructions and tries it out on a home server, but does not write the code or review it line by line. There are automated tests and the AI has gone through the code looking for security problems, but no independent person has audited it. Keep backups and think twice before opening it to the internet.

- **Trackers built in.** Uses the same tracker definitions as Prowlarr, plus any Torznab address. Prowlarr itself can be connected too.
- **Movies and series together,** with your choice of audio languages, quality profiles, scoring rules, upgrades, import lists, a calendar and a trash for everything that gets replaced.
- **Torrent clients:** qBittorrent, Transmission, Deluge, uTorrent.
- **Plex and Jellyfin** libraries are refreshed after every change. Watched state, ratings and the Watchlist can be kept in step between Plex and Trakt.
- **Watching:** when every title was last watched, what is playing now, and suggestions on what to clean up. A file somebody is watching is never replaced or deleted. Who watched is not stored.
- **Statistics:** plays over time, by day and hour, the most played titles, and which ones the server has to convert for a slower device.
- **Notifications** to Telegram, ntfy, e-mail and Discord. You choose what is sent.
- **Works on a phone.** Add it to the home screen and it opens like an app.
- **Private by default.** A password is required, access from the internet is closed until you turn it on, and passkeys are supported.
- **Small.** A single program written in Rust with a SQLite database. The container runs read-only and without root.
- **Languages:** English, German, Italian, Spanish, Slovak.

Ransackarr ships without any trackers. You add the ones you use, and you are responsible for what you download.

## Screenshots

| Movies | Movie detail |
| --- | --- |
| ![Movies](docs/screenshots/movies.jpg) | ![Movie detail](docs/screenshots/movie.jpg) |

| Series, light theme | On a phone |
| --- | --- |
| ![Series](docs/screenshots/series.jpg) | ![Phone](docs/screenshots/phone.png) |

The screenshots show freely available films, see [THIRD-PARTY.md](THIRD-PARTY.md).

## Install

You need a torrent client and a free [TMDB](https://www.themoviedb.org/settings/api) token for titles and posters. The image runs on x86-64 and 64-bit ARM, so also on a Raspberry Pi 4 and 5 with a 64-bit system, on ARM NAS devices and on Apple silicon. Docker picks the right one by itself.

### Docker Compose

```yaml
services:
  ransackarr:
    image: mjmproject/ransackarr:latest
    container_name: ransackarr
    user: "1000:1000"            # the owner of your media files
    ports:
      - "7979:7979"
    volumes:
      - ./config:/config         # the database and backups
      - /path/to/movies:/movies
      - /path/to/series:/tv
      - /path/to/downloads:/downloads:ro
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    restart: unless-stopped
```

The `config` folder must exist and belong to the user from the `user` line. Without that line the container runs as `99:100`, which is what Unraid uses.

### Unraid

The template is in [`unraid/ransackarr.xml`](unraid/ransackarr.xml). Copy it to `/boot/config/plugins/dockerMan/templates-user/` on the flash drive, then choose it in Docker, Add Container.

### Windows

Use Docker Desktop and the Compose file above, with Windows paths such as `C:\media\movies:/movies`. Leave out the `user` line. There is no separate Windows program. This way has not been tested yet, please report what does not work.

### Without Docker

[Releases](https://github.com/Muftinko/ransackarr/releases) have the program for Linux (x86-64 and ARM, Debian 12, Ubuntu 24.04 or newer). On a Mac use Docker. Install `ffmpeg` too, Ransackarr uses its `ffprobe` to read video files.

```
export RANSACKARR_MOVIES=/path/to/movies RANSACKARR_TV=/path/to/series RANSACKARR_DOWNLOADS=/path/to/downloads
./ransackarr     # http://localhost:7979, the database is in ./data
```

It only listens on this computer. For the whole network add `RANSACKARR_LISTEN=0.0.0.0:7979`.

### First start

1. Open `http://your-server:7979` from your home network.
2. Create an account. The page asks for a **setup code**, which is in the container log: `docker logs ransackarr`. Without Docker it is in the terminal.
3. A short introduction walks you through the TMDB token, the torrent client, the library and the trackers.

Movies and series you already have are added in Settings, Library.

## Folders

Ransackarr and the torrent client must see the same downloaded files. If your client calls the folder something other than `/downloads`, enter its name in Settings, Downloads.

Finished files are hard linked into the library when possible, so a seeding torrent takes no extra space. That only works when both folders are in one mount. To get it, map their common parent and tell Ransackarr where things are:

```yaml
    volumes:
      - ./config:/config
      - /path/to/data:/data
    environment:
      RANSACKARR_DOWNLOADS: /data/downloads
      RANSACKARR_MOVIES: /data/movies
      RANSACKARR_TV: /data/series
```

With separate mounts, as in the first example, files are copied.

## Access

A password is asked for everywhere, at home too. Networks that should not need one are added in Settings, Account and access.

To use Ransackarr from outside, put it behind a reverse proxy with HTTPS, set the two variables below and then turn on outside access in Settings. Requests that arrive through an unknown proxy are refused.

Forgotten password: `docker exec ransackarr /ransackarr reset-login`, then create a new account.

## Environment variables

None of them is required.

| Variable | Meaning |
| --- | --- |
| `RANSACKARR_HOSTS` | Domains the app is opened on, for example `ransackarr.example.com` |
| `RANSACKARR_TRUSTED_PROXIES` | Address or network of your reverse proxy, for example `172.18.0.0/16` |
| `RANSACKARR_LOCAL_NETWORKS` | Networks without a password, for example `192.168.1.0/24` |
| `RANSACKARR_DOWNLOADS`, `RANSACKARR_MOVIES`, `RANSACKARR_TV` | Where the folders are inside the container |
| `RANSACKARR_TMDB_TOKEN_FILE` | File with the TMDB token, used when it is not entered in Settings |
| `RANSACKARR_TRACKERS_URL` | Where the tracker definitions are downloaded from |
| `RANSACKARR_LISTEN`, `RANSACKARR_DB` | Listening address and the database file |

## Update and backup

Once a day Ransackarr asks GitHub whether a new version is out and tells you. It never updates itself, and the check can be turned off in Settings, About.

Pull the new image and recreate the container. Before the first start of a new version the database is backed up to `config/backups`. Backups are also made daily and can be restored in Settings, Backups. They contain your tracker sign-ins, so keep them private.

The image tag `dev` is a test build of the `dev` branch for x86-64. It can be broken at any time and its database does not work with an older release, so use `latest` for your library.

## Build from source

```
cargo run        # http://localhost:7979, data in ./data
cargo test
docker build -t ransackarr .
```

A new language is one file in `static/lang/`. The tests list the texts that are missing.

## Security

Please report a security problem privately through the Security tab of this repository, not in a public issue.

## Licence

Copyright (C) 2026 MJMProject. Ransackarr is free software under the [GNU General Public License, version 3](LICENSE). Notices for the data sources and included programs are in [THIRD-PARTY.md](THIRD-PARTY.md).
