# Changes

## 1.3.0 (2027-01-01)
- Automatic seeding stop: set a default target ratio or seeding hours in Settings, Library, and optionally let Ransackarr stop and delete finished torrents once their goal is reached. Tracker-specific goals still take precedence. You can also stop all finished torrents at once on Downloads.
- Quality profiles can now set their own maximum movie and episode size in GB, overriding the general limit (0 removes the limit for that profile).
- Clean up now suggests individual old unwatched seasons of active series too, with Keep and Delete per season, plus filters by Movies, Series and Unwatched.
- Multi-season packs (such as S01-S03) are now supported, and series have an Interactive search button for searching the whole show at once.
- Movies and series can be sorted by Last watched.
- Statistics now have a direct Other versions button on converted movies, and file details warn when a video contains image subtitles (PGS, VOBSUB, DVB) that may cause conversion.
- Fixed adding missing movies from a collection.

## 1.2.6 (2026-12-30)
- The grid of posters is displayed correctly again, 1.2.5 broke it.

## 1.2.5 (2026-12-30)
- Statistics: plays over time, by day of the week and by hour, the most played movies and series.
- Playing now shows whether the file is sent directly or converted, from what to what, the bit rate, and whether the graphics card helps.
- Statistics show which titles have to be converted most often. Neither the viewer nor the device is stored.
- Notifications can also go to Telegram, ntfy and e-mail, not only to Discord.
- A tracker can no longer lead the server into the home network through a domain name. An address you entered yourself works as before.

## 1.2.0 (2026-12-30)
- Movies, series and episodes show when they were last watched and how many times, read from Plex and Jellyfin. Who watched is not stored.
- The sign out button sits right above the version in every browser.
- Clean up: titles nobody has watched for a long time, the largest first. You decide what to delete, files go to the trash. Settings, Library.
- Episode rows have more room on a phone.
- A file somebody is watching right now is not replaced, moved, renamed or deleted. A finished download waits for them.
- Overview shows what is playing now, with the current time and the length.
- Disk check: added titles leave the list one by one, fast clicks wait for their turn instead of failing, and suggestions are there for every folder, not only the first 40.
- Disk check warns when the year of the chosen title does not match the folder.
- Cast and crew photos are larger and no longer cut off.
- Forbidden and preferred words match whole words only: “cam” no longer matches Camera.
- The sign-in to a tracker never leaves encryption when the tracker redirects to http.
- There is no separate macOS program any more, on a Mac use Docker.

## 1.1.0 (2026-12-29)
- The Docker image also runs on 64-bit ARM: Raspberry Pi 4 and 5, ARM NAS devices, Apple silicon.
- Programs for Linux and macOS, for those who do not use Docker.

## 1.0.1 (2026-12-29)
- Sign out is in the side menu and at the end of Settings, on the phone too.
- New versions are looked for on GitHub without any setup. It can be turned off in Settings, About.
- When creating the account, the page says where to find the setup code.
- Labels in Settings are centred.

## 1.0.0 (2026-12-29)
- The first public version.
