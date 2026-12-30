'use strict';
{
  const $ = (id) => document.getElementById(id);
  const main = $('main'), q = $('q');

  // A markup template: every inserted value is escaped, except for the result of another template.
  class Html { constructor(s) { this.s = s; } toString() { return this.s; } }
  const esc = (v) => v instanceof Html ? v.s : Array.isArray(v) ? v.map(esc).join('')
    : v == null || v === false ? '' : String(v).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
  const h = (s, ...v) => new Html(s.map((x, i) => x + (i < v.length ? esc(v[i]) : '')).join(''));

  // Without a session the sign-in is shown instead of the page, on the first start the account form. The returned promise never settles, so nothing goes on.
  let locked = false;
  const bytes = (t) => Uint8Array.from(atob(t.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
  const packed = (b) => btoa(String.fromCharCode(...new Uint8Array(b))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const lock = () => {
    if (!locked) {
      locked = true;
      document.body.classList.add('locked');
      document.querySelectorAll('dialog[open]').forEach((d) => d.close());
      fetch('/api/login').then((r) => r.json()).then((ways) => {
        $('main').innerHTML = h`<section class="card gate"><img src="/icon.png" alt="" width="72" height="72"><h1>Ransackarr</h1>${ways.passkey && window.PublicKeyCredential && h`<button class="pill blue" data-key="in">Sign in with a passkey</button>`}${ways.password && h`<form class="fields" id="gate"><label class="field">Name<input name="name" autocomplete="username" autocapitalize="none" required></label><label class="field">Password<input name="password" type="password" autocomplete="current-password" required></label><button class="pill ${ways.passkey ? 'soft' : 'blue'}">Sign in</button></form>`}${ways.setup && h`<h2>Welcome</h2><p class="sub">Create an account to sign in with. Networks that should not need a password can be added later in Settings.</p><form class="fields" id="setup"><label class="field">Container log code<small>It is on the line Setup code. In Unraid: Docker, the Ransackarr icon, Logs. Elsewhere: docker logs ransackarr</small><input name="code" autocomplete="one-time-code" autocapitalize="characters" spellcheck="false" required></label><label class="field">Name<input name="name" autocomplete="username" autocapitalize="none" required></label><label class="field">Password, at least 10 characters<input name="password" type="password" autocomplete="new-password" minlength="10" required></label><label class="field">Password again<input name="again" type="password" autocomplete="new-password" required></label><button class="pill blue">Create account</button></form>`}${!ways.setup && !ways.password && !ways.passkey && h`<p>Sign-in from outside is not set up.</p>`}<p class="no" id="gatemsg" role="alert"></p></section>`;
      }).catch(() => { $('main').textContent = 'The server did not answer correctly.'; });
    }
    return new Promise(() => {});
  };
  const gate = async (path, body) => {
    const r = await fetch('/api/login' + path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }), data = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(data.error || 'The server did not answer correctly.');
    return data;
  };
  const unlock = async (work) => {
    const say = (t) => { $('gatemsg').textContent = t; };
    say('');
    try { await work(); location.reload(); } catch (e) { say(e.name === 'NotAllowedError' ? 'The sign-in was cancelled' : e.message); }
  };
  const keyIn = () => unlock(async () => {
    const o = await gate('/start', {});
    const c = await navigator.credentials.get({ publicKey: { ...o, challenge: bytes(o.challenge) } });
    await gate('/finish', { id: c.id, client: packed(c.response.clientDataJSON), auth: packed(c.response.authenticatorData), signature: packed(c.response.signature) });
  });

  // Marks a text that is also used as a plain value in the code, so that only the text gets translated.
  const T = (s) => s;
  const cache = new Map();
  const api = (path) => {
    if (!cache.has(path)) {
      const p = fetch('/api/' + path).then((r) => {
        if (r.status === 401) return lock();
        return r.json().catch(() => ({})).then((data) => {
          if (!r.ok) throw new Error(data.error || 'The server did not answer correctly.');
          return data;
        });
      });
      p.catch(() => cache.delete(path));
      cache.set(path, p);
    }
    return cache.get(path);
  };
  // A change on the server. Returns an error as a readable text.
  const send = async (method, path, body) => {
    const r = await fetch('/api/' + path, { method, headers: { 'Content-Type': 'application/json' }, body: body && JSON.stringify(body) });
    if (r.status === 401) return lock();
    const data = r.status === 204 ? {} : await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(data.error || 'The change could not be saved.');
    cache.clear();
    return data;
  };
  const store = {
    get(k) { try { return localStorage.getItem(k); } catch { return null; } },
    set(k, v) { try { localStorage.setItem(k, v); } catch { /* private mode */ } },
  };

  const plain = (s) => s.toLowerCase().normalize('NFD').replace(/\p{M}/gu, '');
  const size = (url, w) => url ? url.replace('/t/p/original/', `/t/p/${w}/`) : null;
  // The browser picks the size by the display. Sources other than TMDB have only one.
  const pic = (url, widths, sizes, more = '') => h`<img src="${size(url, widths[0])}"${url.includes('/t/p/original/') && h` srcset="${widths.map((w) => `${size(url, w)} ${w === 'original' ? 3840 : w.slice(1)}w`).join(', ')}" sizes="${sizes}"`} alt=""${new Html(more)}>`;
  const backdrop = (url) => pic(url, ['w1280', 'original'], 'max(100vw, 820px)');
  const list = (s) => { try { return JSON.parse(s) || []; } catch { return []; } };
  const LANG = { Czech: 'Czech', Slovak: 'Slovak', English: T('English'), German: 'German', Polish: 'Polish', Hungarian: 'Hungarian', Ukrainian: 'Ukrainian', cs: 'Czech', sk: 'Slovak', en: T('English'), de: 'German', pl: 'Polish', hu: 'Hungarian', fr: 'French', it: 'Italian', es: 'Spanish', French: 'French', Italian: 'Italian', Spanish: 'Spanish' };
  const langs = (a) => a.map((l) => LANG[l] || l).join(', ');
  // The audio languages from the settings, the most wanted first.
  let voices = [];
  // The name of the account, when this device is signed in and not only let in by its network.
  const signed = () => api('account').then((a) => a.sessions.some((x) => x.current) && a.name, () => false);
  const heard = () => langs(voices);
  const loadVoices = () => api('settings').then((v) => { voices = v.audio; });
  const gb = (b) => b ? (b / 1e9).toLocaleString('en-GB', { maximumFractionDigits: 1 }) + ' GB' : '';
  const day = (d) => new Date(d).toLocaleDateString('en-GB', { day: 'numeric', month: 'numeric', year: 'numeric' });
  const watched = (p) => p && h`<div class="row"><span>Watched</span><div>${p.count ? join('last on ' + day(p.last * 1000), 'plays: ' + p.count, p.converted && 'converted: ' + p.converted) : 'Not yet'}</div></div>`;
  const shortDay = (d) => new Date(d).toLocaleDateString('en-GB', { weekday: 'short', day: 'numeric', month: 'numeric' });
  const ep = (s, n) => s == null ? '' : `Season ${s}` + (n == null ? '' : `, episode ${n}`);
  const join = (...a) => a.filter(Boolean).join(', ');
  const EVENT = { simulated: 'Dry run', torrentGone: 'Torrent deleted outside Ransackarr', torrentRemoved: 'Torrent deleted with its downloaded files', grabbed: 'Sent to download', downloadFolderImported: 'Added to the library', episodeFileDeleted: 'File deleted', movieFileDeleted: 'File deleted', downloadFailed: 'Download failed', fileFound: 'File found on disk', fileMissing: 'File no longer on disk', versionAdded: 'Another version added', versionRemoved: 'Another version moved to the trash', fileRestored: 'File restored from the trash', fileRenamed: 'Files renamed', fileAssigned: 'File assigned manually' };
  // States as in Radarr and Sonarr: the colour, the name in the legend.
  const MOVIE = { have: 'Downloaded, monitored', kept: 'Downloaded, unmonitored', missing: 'Missing, monitored', skipped: 'Missing, unmonitored', queue: 'Downloading', soon: 'Not released' };
  const SHOW = { next: 'Complete, continuing', have: 'Complete, ended', missing: 'Monitored episodes missing', skipped: 'Unmonitored episodes missing', queue: 'Downloading' };
  const movieState = (m) => m.queued ? 'queue' : m.has_file || m.file ? (m.monitored ? 'have' : 'kept') : !m.released ? 'soon' : m.monitored ? 'missing' : 'skipped';
  const showState = (s, list) => { const sum = (k) => list.reduce((a, x) => a + Number(x[k]), 0); return sum('queued') ? 'queue' : sum('wanted') && s.monitored ? 'missing' : sum('have') < sum('total') ? 'skipped' : s.status === 'ended' ? 'have' : 'next'; };
  const epState = (e, s, now) => e.queued ? 'queue' : e.has_file ? (e.monitored ? 'have' : 'kept') : !e.air_date || e.air_date > now ? 'soon' : e.monitored && s.monitored ? 'missing' : 'skipped';
  const dot = (k) => h`<i class="dot ${k}" aria-hidden="true"></i>`;
  const badge = (k, names = MOVIE) => h`<span class="badge">${dot(k)}${names[k]}</span>`;
  const movieSub = (m) => { const k = movieState(m); return h`${m.year && h`${m.year}<br>`}${dot(k)}${k === 'soon' && m.release_date ? 'out ' + day(m.release_date) : MOVIE[k].toLowerCase()}`; };
  const legend = (names, states, now) => h`<div class="legend" role="group" aria-label="Filter by status"><button data-filter="all" aria-pressed="${now === 'all'}">All <b>${states.length}</b></button>${Object.entries(names).map(([k, t]) => h`<button data-filter="${k}" aria-pressed="${now === k}">${dot(k)}${t} <b>${states.filter((x) => x === k).length}</b></button>`)}</div>`;
  const pct = (a, b) => b ? Math.floor(a / b * 100) : 0;

  const card = (kind, m, sub) => h`<a class="poster" href="#${kind}-${m.id}"><span class="art">${m.poster ? pic(m.poster, ['w342', 'w500', 'w780'], '200px', ' loading="lazy"') : m.title}</span><b>${m.title}</b>${sub && h`<span class="small sub">${sub}</span>`}</a>`;
  const events = (list, withTitle) => list.length ? list.map((e) => h`<div class="row"><span>${shortDay(e.date)}</span><div><div class="strong">${withTitle ? join(e.title, ep(e.season, e.episode)) : EVENT[e.event] || e.event}</div><div class="small sub">${withTitle ? join(EVENT[e.event] || e.event, e.quality) : e.name}</div></div></div>`) : h`<p class="sub">No records yet.</p>`;

  const NAV = [
    ['overview', 'Overview', 'M4 11L12 4L20 11V20H14V14H10V20H4Z'],
    ['movies', 'Movies', 'M4 5H20V19H4ZM8 5V19M16 5V19M4 12H20', 'movies'],
    ['series', 'Series', 'M3 5H21V17H3ZM8 21H16', 'series'],
    ['collections', 'Collections', 'M3 8H17V20H3ZM7 4H21V16'],
    ['calendar', 'Calendar', 'M4 6H20V20H4ZM4 10H20M8 3V7M16 3V7'],
    ['stats', 'Statistics', 'M5 20V11M12 20V4M19 20V14M3 20H21'],
    ['downloads', 'Downloads', 'M12 4V15M7 10L12 15L17 10M4 20H20'],
    ['indexers', 'Indexers', 'M10 4A6 6 0 1 0 10 16A6 6 0 1 0 10 4M15 15L20 20'],
    ['status', 'Status', 'M12 21C7 17 3 13.5 3 9A4.5 4.5 0 0 1 12 7A4.5 4.5 0 0 1 21 9C21 13.5 17 17 12 21Z'],
    ['events', 'Events', 'M4 12H8L10.5 6L14 18L16.5 12H20'],
    ['settings', 'Settings', 'M4 7H20M4 12H20M4 17H20M9 5V9M15 10V14M8 15V19'],
  ];
  // On a phone only these are in the bottom bar, More opens the others.
  const TABS = ['overview', 'movies', 'series', 'downloads'];
  const glyph = (icon) => h`<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${icon}"/></svg>`;
  const openMore = () => openWin('More', $('mode').textContent, h`<div class="menu">${NAV.filter(([id]) => !TABS.includes(id)).map(([id, name, icon]) => h`<a href="#${id}">${glyph(icon)}<span>${name}</span>${id === 'status' && active.failing > 0 && h`<em class="bad">${active.failing}</em>`}</a>`)}</div>`);
  const drawNav = (now, counts = {}) => {
    $('nav').innerHTML = NAV.map(([id, name, icon, n]) => h`<a${!TABS.includes(id) && new Html(' class="extra"')} href="#${id}" aria-current="${id === now ? 'page' : 'false'}">${glyph(icon)}<span>${name}</span>${id === 'downloads' ? h`<em id="active"></em>` : id === 'status' ? h`<em id="failing" class="bad"></em>` : h`<small>${counts[n]}</small>`}</a>`).join('') + h`<button data-more aria-current="${NAV.some(([id]) => id === now) && !TABS.includes(now) ? 'page' : 'false'}">${glyph('M5 12H5.01M12 12H12.01M19 12H19.01')}<span>More</span><em id="morebad" class="bad"></em></button>`;
    drawActive();
  };
  // The number of downloads at the Downloads item, red when there is a problem.
  const active = { n: 0, bad: 0, failing: 0 };
  const drawActive = () => { const e = $('active'), f = $('failing'); if (!e) return; f.textContent = $('morebad').textContent = active.failing || ''; f.setAttribute('aria-label', `Not working: ${active.failing}`); e.textContent = active.n || ''; e.className = active.bad ? 'bad' : ''; e.setAttribute('aria-label', active.bad ? `Downloads: ${active.n}, with a problem: ${active.bad}` : `Downloads: ${active.n}`); };

  // Every page remembers its own selection.
  const filter = {};
  const seg = (name, items, now) => h`<div class="seg">${Object.entries(items).map(([k, t]) => h`<button data-${new Html(name)}="${k}" aria-pressed="${k === now}">${t}</button>`)}</div>`;

  const seasonsOf = (data) => {
    const by = {};
    for (const s of data.seasons) (by[s.series_id] ||= []).push(s);
    return by;
  };
  const has = (m, need) => plain(m.title + ' ' + (m.local_title || '')).includes(need);
  const hitCard = (x) => card(x.kind === 'movie' ? 'addmovie' : 'addshow', { id: x.tmdb_id, title: x.title, poster: x.poster }, join(x.kind === 'movie' ? 'Movie' : 'TV series', x.year));

  // The common header of a detail. TMDB data (x) takes precedence, it is in the interface language.
  const head = (m, x, genres, runtime, action) => h`<section class="hero">${(x?.fanart || m.fanart) && backdrop(x?.fanart || m.fanart)}<div class="pad"><div class="duo">${m.poster && pic(m.poster, ['w342', 'w500', 'w780'], '200px')}<div><h1>${m.title}</h1>${x?.local_title && h`<p class="strong">${x.local_title}</p>`}<p>${join(m.year, runtime && runtime + ' min', (x?.genres.length ? x.genres : genres).join(', '))}</p>${x?.rating && h`<p>TMDB rating ${x.rating.toLocaleString('en-GB', { maximumFractionDigits: 1 })} of 10 (${x.votes.toLocaleString('en-GB')} votes)</p>`}<p>${x?.overview || m.overview}</p>${x?.makers.length > 0 && h`<p>${x.kind === 'movie' ? 'Director' : 'Created by'}: ${x.makers.join(', ')}</p>`}<div class="acts">${action}${x?.trailer && h`<a class="pill" href="${x.trailer}" target="_blank" rel="noopener noreferrer">Trailer</a>`}</div></div></div></div></section>`;
  const people = (x) => x?.cast.length > 0 && h`<section class="block"><h2>Cast</h2><div class="shelf">${x.cast.map((p) => h`<div class="face"><span class="art">${p.photo ? h`<img src="${size(p.photo, 'w185')}" alt="" loading="lazy">` : p.name[0]}</span><b>${p.name}</b><span class="small sub">${p.role}</span></div>`)}</div></section>`;
  const crew = (x) => x?.crew?.length > 0 && h`<section class="block"><h2>Crew</h2><div class="shelf">${x.crew.map((p) => h`<div class="face"><span class="art">${p.photo ? h`<img src="${size(p.photo, 'w185')}" alt="" loading="lazy">` : p.name[0]}</span><b>${p.name}</b><span class="small sub">${p.role}</span></div>`)}</div></section>`;
  const similar = (x) => x?.similar.length > 0 && h`<section class="block"><h2>Similar</h2><div class="shelf">${x.similar.map(hitCard)}</div></section>`;
  // Quality profiles. They are loaded from the server before the first drawing.
  let QUALITY = { any: 'Any', '1080p': '1080p', '2160p': '4K' };
  const loadProfiles = async () => { cache.delete('profiles'); QUALITY = Object.fromEntries((await api('profiles')).profiles.map((p) => [p.id, p.name])); };
  // Root folders. The choice is shown only when there is something to choose from.
  let ROOTS = [];
  const loadRoots = async () => { cache.delete('status'); ROOTS = (await api('status')).roots; };
  const rootsOf = (kind) => ROOTS.filter((r) => r.kind === kind).map((r) => r.path);
  const rootField = (kind) => rootsOf(kind).length > 1 && h`<fieldset><legend>Folder</legend><select name="root" aria-label="Folder">${choices(Object.fromEntries(rootsOf(kind).map((p) => [p, p])))}</select></fieldset>`;
  const watchField = h`<label class="check"><input type="checkbox" name="monitored" checked>Monitor, automation may download it</label>`;
  const FOLLOW = { all: 'All episodes', future: 'Future episodes only', last: 'Latest season only', none: 'Nothing' };
  const choices = (map, now) => Object.entries(map).map(([k, t]) => h`<option value="${k}"${k === now && new Html(' selected')}>${t}</option>`);
  // Search results. Accepted ones come first, rejected ones have a reason.
  const release = (r) => h`<div class="rel"><div class="grow"><div class="strong">${r.title}</div><div class="small sub">${join(r.summary, gb(r.size), `${r.seeders} seeders`, r.published && day(r.published))}</div><div class="small ${r.accepted ? 'yes' : 'no'}">${r.accepted ? 'Matches' : r.rejections.join(', ')}</div>${r.compare && h`<div class="small sub">${r.compare}</div>`}</div><div class="acts"><button class="pill ${r.accepted ? 'blue' : 'soft'}" data-grab="${r.id}">${r.compare ? 'Replace' : 'Download'}</button><button class="pill soft" data-block="${r.id}">Block</button></div></div>`;
  const results = (list, seed) => { const n = list.filter((r) => r.accepted).length, other = list.filter((r) => /^(Name does not match|Another title)/.test(r.rejections[0])); return h`<h3>Available versions</h3><p class="sub">${list.length ? `${n} of ${list.length} match. The first one is the best.` : 'The tracker found nothing.'}</p>${list.some((r) => r.compare) && h`<p class="sub">The Replace button downloads the new version and then moves yours to the trash.</p>`}${list.length > 0 && h`<label class="switch"><span class="grow"><span class="strong">Seed after download</span><span class="small sub">Off: the file moves to the library and the torrent is deleted with its downloaded files.</span></span><input type="checkbox" role="switch" id="seed"${seed && new Html(' checked')}></label>`}${list.filter((r) => !other.includes(r)).map(release)}${other.length > 0 && h`<details class="other"><summary><span>Other titles</span><span class="sub small">${other.length}</span></summary>${other.map(release)}</details>`}`; };
  // The status is loaded outside the page, an unavailable service would hold it up.
  let health = null;
  const healthView = () => {
    if (!health) return h`<p class="sub" role="status">Checking…</p>`;
    if (health.error) return h`<section class="card"><p class="no">${health.error}</p></section>`;
    const DOT = { ok: 'have', warn: 'skipped', bad: 'missing', off: 'kept' }, bad = health.items.filter((i) => i.state === 'bad').length, warn = health.items.filter((i) => i.state === 'warn').length;
    const group = (name, list) => list.length > 0 && h`<section class="card"><h2>${name}</h2>${list.map((i) => h`<a class="rel health" href="#${i.page}"><div class="grow"><div class="strong">${dot(DOT[i.state])}${i.name}</div><div class="small ${i.state === 'bad' ? 'no' : 'sub'}">${i.text}</div></div></a>`)}</section>`;
    const disk = (i) => i.key.startsWith('disk') || i.key === 'downloads', tracker = (i) => i.key.startsWith('tracker') || i.key === 'prowlarr', own = (i) => ['queue', 'backup', 'version'].includes(i.key);
    return h`<p class="strong" role="status">${bad ? `Not working: ${bad}` : warn ? 'Everything is running' : 'Everything is fine'}${warn > 0 && `, to look at: ${warn}`}</p><div class="cards">${group('Disks', health.items.filter(disk))}${group('Services', health.items.filter((i) => !disk(i) && !tracker(i) && !own(i)))}${group('Searching', health.items.filter(tracker))}${group('Ransackarr', health.items.filter(own))}</div>`;
  };
  const clock = (s, long) => { const two = (n) => String(n).padStart(2, '0'), hours = Math.floor(s / 3600), m = Math.floor(s / 60) % 60; return (long ? hours + ':' + two(m) : m) + ':' + two(Math.floor(s) % 60); };
  const playTime = (at, length) => length > 0 ? clock(at, length >= 3600) + ' / ' + clock(length, length >= 3600) : clock(at, at >= 3600);
  // Between two questions to Plex the time runs here.
  let playingNow = [], playingFrom = 0;
  const tickPlaying = () => $('playing')?.querySelectorAll('.playing').forEach((row, i) => {
    const p = playingNow[i];
    if (!p || p.paused) return;
    const at = p.at + (Date.now() - playingFrom) / 1000, now = p.length > 0 ? Math.min(at, p.length) : at;
    row.querySelector('.time').textContent = playTime(now, p.length);
    if (p.length > 0) row.querySelector('.bar i').style.width = now / p.length * 100 + '%';
  });
  // How the server sends it: the file as it is, or converted for a slower device.
  const lines = (n) => n === 2160 ? '4K' : n ? n + 'p' : '';
  const rate = (k) => k ? (k / 1000).toLocaleString('en-GB', { maximumFractionDigits: 1 }) + ' Mb/s' : '';
  const both = (a, b) => a && b && a !== b ? a + ' → ' + b : b || a;
  const side = (s) => [lines(s.height), s.video].filter(Boolean).join(' ');
  const sending = (s) => {
    const t = s.target || s.source;
    if (!s.source.height && !t.height) return '';
    if (!s.video && !s.audio) return h`<div class="small sub"><span class="how direct"></span><span>Direct play</span>: ${join(side(s.source), s.source.sound, rate(s.source.kbps))}</div>`;
    return h`<div class="small sub"><span class="how"></span><span>${s.video ? 'Converting' : 'Converting the sound only'}</span>: ${join(both(side(s.source), s.video && side(t)), both(s.source.sound, s.audio && t.sound), both(rate(s.source.kbps), rate(t.kbps)))}${s.hardware && h`, <span>on the graphics card</span>`}${s.subtitles && h`<div>Subtitles are being drawn into the picture</div>`}${s.reasons.length > 0 && h`<div><span>Reason given by the server</span>: ${s.reasons.join(', ')}</div>`}</div>`;
  };
  // What is playing now. It is asked separately, so that a slow Plex does not hold the page.
  const loadPlaying = async () => {
    if (!$('playing')) return;
    let l = [];
    try { l = await fetch('/api/playing').then((r) => r.ok ? r.json() : []); } catch { /* the server is restarting */ }
    if ($('playing')) $('playing').innerHTML = h`${l.length > 0 && h`<section class="card block"><h2>Playing now</h2>${l.map((p) => h`<div class="rel playing"><div class="grow"><a class="strong" href="#${p.kind === 'movie' ? T('movie') : 'show'}-${p.id}">${p.title}</a><div class="small sub">${p.part && ep(p.part[0], p.part[1]) + ', '}<span class="time">${playTime(p.at, p.length)}</span>${p.paused && h`, <span>paused</span>`}</div>${sending(p.how)}${p.length > 0 && h`<div class="bar" style="margin:8px 0"><i style="width:${p.at / p.length * 100}%"></i></div>`}</div></div>`)}</section>`}`;
    playingNow = l; playingFrom = Date.now();
  };
  const loadHealth = async () => { cache.delete('health'); try { health = await api('health'); } catch (e) { health = { error: e.message }; } if ($('health')) $('health').innerHTML = healthView(); };
  const REASON = { daily: 'automatic', manual: T('manual'), update: 'before an update', restore: 'before a restore' };
  const address = (name, value) => h`<label class="field wide">${name}<input class="address" readonly value="${value}"></label>`;
  const finder = (m) => h`<button class="pill" data-find='${JSON.stringify({ kind: 'movie', id: m.id, all: !!m.file })}'>Interactive search</button>`;
  const fact = (name, value) => value && h`<div class="row"><span>${name}</span><div>${value}</div></div>`;
  // What is in the library now: a movie, one episode or a summary of a season.
  const mine = (files) => {
    if (!files.length) return h`<section class="now"><h3>Now</h3><p class="sub">Not in the library yet.</p></section>`;
    const count = (get) => { const n = new Map(); for (const f of files) { const k = get(f) || 'unknown'; n.set(k, (n.get(k) || 0) + 1); } return [...n].sort((a, b) => b[1] - a[1]).map(([k, c]) => n.size > 1 ? `${k} (${c}×)` : k).join(', '); };
    const sizes = new Map(files.map((f) => [f.file, f.size || 0]));
    return h`<section class="now"><h3>You have now</h3>${files.length > 1 && fact('Episodes', String(files.length))}${fact('Quality', count((f) => f.quality))}${fact('Languages', count((f) => langs(list(f.languages))))}${fact('Size', gb([...sizes.values()].reduce((a, b) => a + b, 0)))}${files.length === 1 && fact('File', files[0].file.split('/').pop())}</section>`;
  };
  const openVersions = async (what) => {
    const win = $('win'), body = $('winbody'), me = ++opened, key = (what.kind === 'movie' ? 'movies/' : 'series/') + what.id;
    $('wintitle').textContent = what.all ? 'Other versions' : 'Versions to download';
    $('winsub').textContent = '';
    body.innerHTML = h`<p class="sub" role="status">Loading…</p>`;
    if (!win.open) win.showModal();
    // A late response must not overwrite a window that belongs to another title in the meantime.
    const put = (html) => { if (me === opened && win.open) body.innerHTML = html; };
    let now = '';
    try {
      cache.delete(key);
      const d = await api(key);
      if (me !== opened) return;
      const files = d.movie ? [d.movie].filter((m) => m.file) : d.episodes.filter((e) => e.file && e.season === what.season && (what.episode == null || e.number === what.episode));
      $('winsub').textContent = join((d.movie || d.series).title, ep(what.season, what.episode));
      now = mine(files);
      put(h`${now}<p class="sub" role="status">Searching the tracker…</p>`);
      const [found, s] = await Promise.all([send('POST', 'releases', what), api('settings')]);
      put(h`${now}${results(found, s.seed)}`);
    } catch (err) {
      put(h`${now}<p>${err.message}</p><button class="pill soft" data-find='${JSON.stringify(what)}'>Try again</button>`);
    }
  };
  let toastTimer = 0;
  const toast = (text) => { clearTimeout(toastTimer); $('toast').textContent = text; toastTimer = setTimeout(() => { $('toast').textContent = ''; }, 5000); };
  // Disk check: corrects files of the known ones, offers unknown folders for adding.
  const options = (hits) => hits.length ? hits.map((x) => h`<option value="${x.tmdb_id}" data-year="${x.year || ''}">${join(x.title, x.year)}</option>`) : h`<option value="">Nothing found</option>`;
  let owned = new Map();
  const loadOwned = async (kind) => { owned = new Map((kind === 'movie' ? await api('movies') : (await api('series')).series).map((x) => [x.tmdb_id, x])); };
  // By the chosen title it offers adding, or the choices for a movie that already has a file.
  const otherYear = (row) => { const a = row.dataset.name.match(/\((\d{4})\)/)?.[1], b = row.querySelector('select').selectedOptions[0]?.dataset.year; return a && b && a !== b; };
  const rowState = (row) => {
    const id = +row.querySelector('select').value, own = owned.get(id), out = row.querySelector('[role=status]'), acts = row.querySelector('.rowacts'), movie = row.dataset.kind === 'movie';
    const taken = own && (!movie || own.has_file);
    if (taken) row.dataset.sure = 'false';
    const sure = row.dataset.sure === 'true';
    out.className = 'small ' + (sure ? 'yes' : 'no');
    out.textContent = !id ? 'Try another name' : taken ? (movie ? `You already have this movie: ${join(own.quality, gb(own.size))}` : 'This series is already in the library, the episodes will move to it') : sure ? (/\(\d{4}\)/.test(row.dataset.name) ? 'Name and year match' : 'Name matches') : otherYear(row) ? 'The year does not match the folder, check that the title is right' : 'Check that the title is right';
    acts.innerHTML = taken ? h`<button class="pill blue" data-adopt="version">${movie ? 'Add as another version' : 'Add missing episodes'}</button><button class="pill soft" data-adopt="replace">${movie ? 'Replace' : 'Replace existing ones too'}</button>` : h`<button class="pill ${sure ? 'blue' : 'soft'}" data-adopt="new"${!id && new Html(' disabled')}>Add</button>`;
  };
  const openScan = async (kind) => {
    const me = ++opened, put = (html) => { if (me === opened && $('win').open) $('winbody').innerHTML = html; };
    $('wintitle').textContent = 'Disk check';
    $('winsub').textContent = kind === 'movie' ? 'Movies' : 'Series';
    $('winbody').innerHTML = h`<p class="sub" role="status">Going through folders…</p>`;
    if (!$('win').open) $('win').showModal();
    try {
      const r = await send('POST', 'scan/' + kind); await loadOwned(kind); const part = (name, l) => l.length > 0 && h`<details class="other"><summary><span>${name}</span><span class="sub small">${l.length}</span></summary>${l.map((x) => h`<p class="small line">${x}</p>`)}</details>`;
      const sure = r.unknown.filter((x) => { const own = owned.get(x.hits[0]?.tmdb_id); return x.sure && !(own && (kind !== 'movie' || own.has_file)); }).length;
      put(h`${r.unknown.length ? h`<h3>New on disk <span class="sub small" id="foundleft">${r.unknown.length}</span></h3><p class="sub">Pick the right title and add it. It is added unmonitored, so nothing downloads for it by itself.</p>${sure > 1 && h`<div class="acts tools"><button class="pill blue" data-adoptall>Add all certain (${sure})</button></div>`}${r.unknown.map((x) => h`<div class="rel found" data-kind="${kind}" data-root="${x.root}" data-name="${x.name}" data-sure="${x.sure}"><div class="grow"><div class="strong">${x.name}</div><div class="small sub">${join(!['/movies', '/tv'].includes(x.root) && x.root, x.loose ? 'loose file, it will get its own folder' : `videos: ${x.videos}`, gb(x.size))}</div><div class="pick"><select aria-label="Title">${options(x.hits)}</select><input type="search" value="${x.title}" aria-label="Search for another title"><button class="pill soft" data-lookup="1">Search</button></div><div class="small" role="status"></div></div><div class="acts rowacts"></div></div>`)}` : h`<p>All folders with a video are already in the library.</p>`}
        ${part('Files added', r.found)}${part('Files no longer on disk', r.gone)}${part('Unidentified videos', r.unclear)}`);
      if (me === opened) $('winbody').querySelectorAll('.found').forEach(rowState);
      show(true);
    } catch (err) { put(h`<p>${err.message}</p><button class="pill soft" data-scan="${kind}">Try again</button>`); }
  };
  // Added titles leave the list one by one, the numbers follow them.
  const foundLeft = () => {
    const rows = [...$('winbody').querySelectorAll('.found:not(.gone)')], all = $('winbody').querySelector('[data-adoptall]'), sure = rows.filter((x) => x.dataset.sure === 'true').length;
    if ($('foundleft')) $('foundleft').textContent = rows.length;
    if (all) { all.textContent = `Add all certain (${sure})`; all.parentElement.hidden = !sure; }
  };
  const leave = (row) => { row.classList.add('gone'); foundLeft(); setTimeout(() => { row.remove(); if ($('foundleft') && !$('winbody').querySelector('.found')) $('foundleft').parentElement.nextElementSibling.textContent = 'All folders with a video are already in the library.'; }, 900); };
  // The library takes one title at a time, the next ones wait here for their turn.
  let adopting = Promise.resolve();
  const adoptRow = async (row, b = row.querySelector('[data-adopt=new]')) => {
    const out = row.querySelector('[role=status]'), id = +row.querySelector('select').value, how = b?.dataset.adopt;
    if (!id || !b || b.disabled) return;
    // A second click confirms the replacement, the original file goes to the trash.
    if (how === 'replace' && !b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Really replace?'; out.textContent = row.dataset.kind === 'movie' ? 'The file you have now will move to the trash.' : 'The episodes you have now will move to the trash.'; return; }
    const all = row.querySelectorAll('button, select, input');
    all.forEach((x) => { x.disabled = true; });
    out.className = 'small sub'; out.textContent = 'Waiting for its turn…';
    const before = adopting; let next; adopting = new Promise((r) => { next = r; });
    await before;
    try {
      // An earlier row may have just added the same title.
      if (how === 'new' && owned.get(id) && (row.dataset.kind !== 'movie' || owned.get(id).has_file)) { all.forEach((x) => { x.disabled = false; }); rowState(row); foundLeft(); return; }
      out.textContent = 'Working…';
      const done = await send('POST', 'adopt', { kind: row.dataset.kind, root: row.dataset.root, name: row.dataset.name, tmdb_id: id, ...(how !== 'new' && { how }) });
      row.dataset.sure = 'false'; row.querySelector('.rowacts').innerHTML = '';
      out.className = 'small yes'; out.textContent = done.note || (how === 'version' ? 'Added as another version' : how === 'replace' ? 'Replaced' : 'Added');
      await loadOwned(row.dataset.kind).catch(() => {});
      if (done.note) foundLeft(); else leave(row);
      $('winbody').querySelectorAll('.found:not(.gone)').forEach((x) => { const s = x.querySelector('select'); if (x !== row && !s.disabled && +s.value === id) rowState(x); });
      show(true);
    } catch (err) { all.forEach((x) => { x.disabled = false; }); rowState(row); out.className = 'small no'; out.textContent = err.message; } finally { next(); }
  };
  const adoptAll = async (b) => { b.disabled = true; await Promise.all([...$('winbody').querySelectorAll('.found[data-sure=true]')].map((row) => adoptRow(row))); b.disabled = false; foundLeft(); };
  const lookup = async (row) => {
    const text = row.querySelector('input').value.trim(), out = row.querySelector('[role=status]');
    if (text.length < 2) return;
    out.className = 'small sub'; out.textContent = 'Searching…';
    try {
      const hits = (await api('search?all=true&q=' + encodeURIComponent(text))).filter((x) => x.kind === row.dataset.kind);
      row.querySelector('select').innerHTML = hits.length ? h`${options(hits)}`.s : options(hits).s;
      row.dataset.sure = 'false';
      rowState(row);
    } catch (err) { out.className = 'small no'; out.textContent = err.message; }
  };
  const watch = (kind, m) => h`<button class="pill" data-watch="${kind}/${m.id}" data-on="${m.monitored}">${m.monitored ? 'Stop monitoring' : 'Monitor'}</button>`;
  // The real contents of the file by ffprobe.
  const track = (l) => l ? LANG[l] || l : 'language not stated';
  const videoText = (v) => join(v.width > 0 && `${v.width} × ${v.height}`, v.video, v.bits > 8 && v.bits + ' bit', v.hdr.join(' + '));
  const fileInfo = (v) => v && h`${fact('Video', videoText(v))}${fact('Audio', v.audio.length > 0 && v.audio.map((t) => h`<div>${join(track(t.language), [t.codec, t.channels].filter(Boolean).join(' '))}</div>`))}${fact('Subtitles in the file', v.subtitles.map(track).join(', '))}${fact('Length', v.seconds > 59 && Math.round(v.seconds / 60) + ' min')}`;
  const change = (kind, m) => h`<form class="opts" data-change="${kind}/${m.id}"><label>Quality<select name="quality">${choices(QUALITY, m.want_quality || 'any')}</select></label><label class="check"><input type="checkbox" name="dub"${m.want_dub && new Html(' checked')}>Require audio: ${heard()}</label>${kind === 'series' && h`<label>Monitor <select name="follow"><option value="">${m.follow ? 'Selected episodes' : 'Custom selection'}</option>${choices(FOLLOW, m.follow)}</select></label>`}<span class="small sub" role="status"></span></form>`;
  // The bar of a detail, modelled on Radarr and Sonarr.
  const tools = (kind, m) => [h`<button class="pill" data-fresh="${kind}/${m.id}">Refresh and scan</button>`, !m.file && h`<button class="pill" data-seek="${kind}/${m.id}">${kind === 'movie' ? 'Search for the movie' : 'Search missing'}</button>`, kind === 'movie' && finder(m), watch(kind, m), h`<button class="pill" data-names="${kind}/${m.id}" data-title="${m.title}">Rename preview</button>`, h`<button class="pill" data-files="${kind}/${m.id}" data-title="${m.title}">Manage files</button>`, h`<button class="pill" data-delete="${kind}/${m.id}" data-title="${m.title}">Delete</button>`];
  const openWin = (title, sub, html) => { opened++; $('wintitle').textContent = title; $('winsub').textContent = sub; $('winbody').innerHTML = html; if (!$('win').open) $('win').showModal(); return opened; };
  const openNames = async (path, title) => {
    const me = openWin('Rename preview', title, h`<p class="sub" role="status">Loading…</p>`);
    let html;
    try {
      cache.delete(`library/${path}/rename`);
      const l = await api(`library/${path}/rename`), ok = l.filter((x) => !x.problem);
      html = h`${!l.length ? h`<p>All files already follow the pattern.</p>` : h`<form id="names" data-path="${path}">${l.map((x) => h`<label class="rel"><input type="checkbox" class="tick" name="file" value="${x.from}"${x.problem ? new Html(' disabled') : new Html(' checked')}><span class="grow"><span class="small sub">${x.from}</span><br><span class="strong">${x.to}</span>${x.problem && h`<br><span class="small no">${x.problem}</span>`}</span></label>`)}<div class="acts tools"><button class="pill blue"${!ok.length && new Html(' disabled')}>Rename selected</button></div><p class="small" role="status"></p></form>`}<p class="small sub">Change the name pattern in <a class="link" href="#settings-library">settings</a>, section Library. Subtitles are renamed together with the video.</p>`;
    } catch (e) { html = h`<p class="no">${e.message}</p>`; }
    if (me === opened) $('winbody').innerHTML = html;
  };
  const say = (f, e) => { const out = f.querySelector('[role=status]'); out.className = 'small ' + (e instanceof Error ? 'no' : 'sub'); out.textContent = e instanceof Error ? e.message : e; };
  const saveNames = (f) => {
    const files = new FormData(f).getAll('file');
    if (!files.length) return say(f, new Error('Pick at least one file'));
    say(f, 'Renaming…');
    send('POST', `library/${f.dataset.path}/rename`, { files }).then((r) => { $('win').close(); toast(`Files renamed: ${r.renamed}`); show(true); }, (e) => say(f, e));
  };
  // Episodes written as "4, 5" to numbers.
  const numbers = (text) => (text.match(/\d+/g) || []).map(Number);
  const spot = (season, eps) => h`<label class="field">Season<input name="season" type="number" min="0" step="1" value="${season}"></label><label class="field">Episodes<input name="episodes" value="${eps.join(', ')}" placeholder="e.g. 4 or 4, 5" autocomplete="off"></label>`;
  const openFiles = async (path, title) => {
    const [kind] = path.split('/'), me = openWin('Manage files', title, h`<p class="sub" role="status">Loading…</p>`);
    let html;
    try {
      cache.delete(`library/${path}/files`);
      const d = await api(`library/${path}/files`), roots = rootsOf(kind).filter((r) => !d.path.startsWith(r + '/'));
      html = h`<p class="sub">Folder <code>${d.path}</code></p>${d.files.map((f) => { const g = f.guess || [], eps = f.episodes.length ? f.episodes : g[1] || [], what = kind === 'movie' ? { main: 'Main file', version: 'Another version' }[f.role] : f.episodes.length && f.episodes.map((n) => ep(f.season, n)).join(', '); return h`<div class="rel"><div class="grow"><div class="strong">${f.file}</div><div class="small sub">${join(f.quality, gb(f.size))}</div><div class="small ${what ? 'yes' : 'no'}">${what || 'Not assigned'}</div></div><div class="acts">${kind === 'movie' ? h`${f.role !== 'main' && h`<button class="pill soft" data-put="${path}" data-file="${f.file}" data-main="1">Make it the main file</button>`}${!f.role && h`<button class="pill soft" data-put="${path}" data-file="${f.file}">Add as a version</button>`}` : ''}<button class="pill soft" data-bin="${path}" data-file="${f.file}">To trash</button></div>${kind === 'series' && h`<details class="wide full"><summary><span>Change episode</span></summary><form class="fields put" data-path="${path}" data-file="${f.file}">${spot(f.season ?? g[0] ?? '', eps)}<div class="acts"><button class="pill soft">Save</button></div><p class="small" role="status"></p></form></details>`}</div>`; })}${!d.files.length && h`<p>There is no video in the folder.</p>`}
        ${roots.length > 0 && h`<form id="moveone" data-path="${path}"><h3 class="dayline">Move the title to another folder</h3><div class="pick"><select name="root" aria-label="Folder">${choices(Object.fromEntries(roots.map((r) => [r, r])))}</select><button class="pill soft">Move</button></div><p class="small sub" role="status">When moving to another disk, the original stays in the trash.</p></form>`}`;
    } catch (e) { html = h`<p class="no">${e.message}</p>`; }
    if (me === opened) $('winbody').innerHTML = html;
  };
  const putFile = (f) => {
    const season = f.elements.namedItem('season').value, episodes = numbers(f.elements.namedItem('episodes').value);
    if (season === '' || !episodes.length) return say(f, new Error('Fill in both season and episode'));
    send('PUT', `library/${f.dataset.path}/files`, { file: f.dataset.file, season: +season, episodes }).then(() => { toast('File assigned'); show(true); openFiles(f.dataset.path, $('winsub').textContent); }, (e) => say(f, e));
  };
  const moveOne = (f) => { const [kind, id] = f.dataset.path.split('/'); send('POST', 'move', { kind, ids: [+id], root: f.elements.namedItem('root').value }).then(() => { $('win').close(); toast('The move is running, see Events for the result'); }, (e) => say(f, e)); };
  // The manual decision about torrent files that Ransackarr did not recognise.
  const openAssign = async (hash, movie) => {
    const me = openWin('Assign files', movie ? 'Pick the video that is the movie' : 'Files without an episode will not be saved', h`<p class="sub" role="status">Asking the torrent client…</p>`);
    let html;
    try {
      cache.delete(`queue/${hash}/files`);
      const l = await api(`queue/${hash}/files`);
      html = h`<form id="assign" data-hash="${hash}"${movie && new Html(' data-movie="1"')}>${l.map((f, i) => h`<div class="rel" data-file="${f.file}">${movie ? h`<label class="check grow"><input type="radio" name="file" value="${i}"${i === 0 && new Html(' checked')}><span><span class="strong">${f.file.split('/').pop()}</span> <span class="small sub">${gb(f.size)}</span></span></label>` : h`<div class="grow"><div class="strong">${f.file.split('/').pop()}</div><div class="small sub">${gb(f.size)}</div></div><div class="fields spot">${spot(f.guess?.[0] ?? '', f.guess?.[1] || [])}</div>`}${!f.done && h`<div class="small no">Not fully downloaded yet</div>`}</div>`)}${l.length ? h`<div class="acts tools"><button class="pill blue">Save to the library</button></div>` : h`<p>There is no video in the torrent.</p>`}<p class="small sub" role="status">If the torrent is deleted after saving, unassigned files are deleted with it.</p></form>`;
    } catch (e) { html = h`<p class="no">${e.message}</p>`; }
    if (me === opened) $('winbody').innerHTML = html;
  };
  const saveAssign = (f) => {
    const rows = [...f.querySelectorAll('[data-file]')];
    const list = f.dataset.movie ? rows.filter((r) => r.querySelector('input').checked).map((r) => ({ file: r.dataset.file })) : rows.map((r) => ({ file: r.dataset.file, season: +r.querySelector('[name=season]').value, episodes: numbers(r.querySelector('[name=episodes]').value) })).filter((x) => x.episodes.length);
    send('PUT', `queue/${f.dataset.hash}/files`, list).then(() => { $('win').close(); toast('It will be saved within a minute'); show(true); }, (e) => say(f, e));
  };
  const openClaim = async (hash, name) => {
    openWin('Assign to a title', name, h`<p class="sub">Pick a title from the library. After the download the files are saved to it and the torrent keeps seeding.</p><input id="claimq" type="search" data-hash="${hash}" placeholder="Movie or series name" aria-label="Title name" autocomplete="off"><div id="claimout" aria-live="polite"></div>`);
    $('claimq').focus();
  };
  const drawClaim = async () => {
    const need = plain($('claimq').value.trim()), [movies, data] = await Promise.all([api('movies'), api('series')]);
    if (!$('claimout')) return;
    const l = need.length < 2 ? [] : [...movies.map((m) => ['movie', m]), ...data.series.map((s) => ['series', s])].filter(([, m]) => has(m, need)).slice(0, 30);
    $('claimout').innerHTML = h`${l.map(([kind, m]) => h`<div class="rel"><div class="grow"><div class="strong">${m.title}</div><div class="small sub">${join(kind === 'movie' ? 'Movie' : 'TV series', m.year)}</div></div><button class="pill soft" data-claimto="${kind}/${m.id}">Select</button></div>`)}${need.length > 1 && !l.length && h`<p class="sub">There is no such title in the library, add it first.</p>`}`;
  };
  // Selecting several titles at once.
  let picked = null;
  const pickKind = () => location.hash === '#series' ? 'series' : 'movie';
  const drawPicked = () => {
    document.body.classList.toggle('picking', !!picked);
    $('bulk').hidden = !picked;
    if (!picked) return;
    for (const a of main.querySelectorAll('a[href^="#movie-"], a[href^="#show-"]')) { const on = picked.has(+a.hash.split('-')[1]); a.classList.toggle('on', on); a.setAttribute('aria-selected', on); }
    const none = !picked.size && new Html(' disabled');
    $('bulk').innerHTML = h`<b>Selected: ${picked.size}</b><button class="pill soft" data-pickall>All<span class="far"> shown</span></button><button class="pill blue" data-bulk="edit"${none}>Edit</button><button class="pill soft" data-bulk="names"${none}>Rename<span class="far"> files</span></button><button class="pill soft" data-bulk="delete"${none}>Delete</button><button class="pill soft" data-pickend>Done</button>`;
  };
  const openBulk = (what) => {
    const kind = pickKind(), n = picked.size, sub = `${kind === 'movie' ? 'Movies' : 'Series'}: ${n}`, keep = { '': 'No change' }, yes = { ...keep, yes: 'Yes', no: 'No' };
    const field = (name, text, map) => h`<label class="field">${text}<select name="${name}">${choices(map)}</select></label>`;
    const foot = (text, cls) => h`<div class="acts tools"><button class="pill ${cls}">${text}</button><button type="button" class="pill soft" data-close>Cancel</button></div><p class="small" role="status"></p>`;
    if (what === 'edit') openWin('Edit several', sub, h`<form id="bulkform" data-what="edit"><div class="fields">${kind === 'movie' ? field('monitored', 'Monitor', yes) : field('follow', 'What to monitor', { ...keep, ...FOLLOW })}${field('quality', 'Quality', { ...keep, ...Object.fromEntries(Object.entries(QUALITY).map(([k, t]) => [' ' + k, t])) })}${field('dub', 'Require preferred audio', yes)}${rootsOf(kind).length > 1 && field('root', 'Move to folder', { ...keep, ...Object.fromEntries(rootsOf(kind).map((r) => [r, r])) })}</div>${foot('Save', 'blue')}</form>`);
    if (what === 'names') openWin('Rename files', sub, h`<form id="bulkform" data-what="names"><p>Files of the selected titles are renamed by the pattern from settings. Files with a problem stay as they are. Each title has its own preview.</p>${foot('Rename', 'blue')}</form>`);
    if (what === 'delete') { const way = (v, name, text, on) => h`<label class="switch"><span class="grow"><span class="strong">${name}</span><span class="small sub">${text}</span></span><input type="radio" name="what" value="${v}"${on && new Html(' checked')}></label>`; openWin('Delete several', sub, h`<form id="bulkform" data-what="delete">${way('title', 'Only the titles from Ransackarr', 'The files stay on the disk.', true)}${way('files', 'Files only', 'The titles stay but are no longer monitored. The files go to the trash.')}${way('all', 'Titles and files', 'Whole folders go to the trash.')}<label class="switch"><span class="grow"><span class="strong">Do not add again from lists</span></span><input type="checkbox" role="switch" name="exclude" checked></label>${foot('Delete', 'danger')}</form>`); }
  };
  const runBulk = async (f) => {
    const d = new FormData(f), kind = pickKind(), ids = [...picked], b = f.querySelector('button'), bad = [], me = opened, yes = (k) => d.get(k) && { [k]: d.get(k) === 'yes' };
    const change = { ...yes('monitored'), ...yes('dub'), ...(d.get('quality') && { quality: d.get('quality').trim() }) }, follow = d.get('follow'), root = d.get('root');
    if (f.dataset.what === 'edit' && !Object.keys(change).length && !follow && !root) return say(f, new Error('Pick what to change'));
    b.disabled = true;
    let count = 0;
    for (const [i, id] of ids.entries()) {
      if (me === opened) say(f, `Working ${i + 1} of ${ids.length}…`);
      const path = `library/${kind}/${id}`;
      try {
        if (f.dataset.what === 'delete') await send('DELETE', path, { what: d.get('what'), exclude: d.get('what') !== 'files' && d.has('exclude') });
        if (f.dataset.what === 'names') count += (await send('POST', path + '/rename', {})).renamed;
        if (f.dataset.what === 'edit') { if (Object.keys(change).length) await send('PUT', path, change); if (follow) await send('PUT', path, { follow }); }
      } catch (e) { bad.push(e.message); }
    }
    if (root) try { await send('POST', 'move', { kind, ids, root }); } catch (e) { bad.push(e.message); }
    b.disabled = false;
    if (bad.length && me === opened) say(f, new Error(`Failed: ${bad.length}. ${bad[0]}`));
    else { if (me === opened) $('win').close(); toast(bad.length ? `Failed: ${bad.length}. ${bad[0]}` : root ? 'The move is running, see Events for the result' : f.dataset.what === 'names' ? `Files renamed: ${count}` : 'Done'); if (picked && !bad.length) picked = null; }
    show(true);
  };
  const openDelete = async (path, title, season, episode) => {
    const part = season != null, [kind, id] = path.split('/'), me = ++opened;
    $('wintitle').textContent = 'Delete'; $('winsub').textContent = join(title, part && ep(+season, episode));
    $('winbody').innerHTML = h`<p class="sub" role="status">Loading…</p>`;
    if (!$('win').open) $('win').showModal();
    try {
      const [d, qu, s] = await Promise.all([api((kind === 'movie' ? 'movies/' : 'series/') + id), api('queue').catch(() => ({ downloads: [], seeding: [] })), api('settings')]);
      if (me !== opened) return;
      const own = (x) => (kind === 'movie' ? x.movie_id : x.series_id) === +id && (!part || x.season === +season);
      const files = d.movie ? [d.movie, ...d.versions].filter((f) => f.file) : [...new Map(d.episodes.filter((e) => e.file && (!part || e.season === +season) && (episode == null || e.number === +episode)).map((e) => [e.file, e])).values()];
      const loading = episode == null && qu.downloads.some(own), seeds = episode == null && qu.seeding.some(own), after = s.trash_days ? `they are deleted for good after ${s.trash_days} days` : 'you delete them there yourself';
      const way = (v, name, text, on) => h`<label class="switch"><span class="grow"><span class="strong">${name}</span><span class="small sub">${text}</span></span><input type="radio" name="what" value="${v}"${on && new Html(' checked')}></label>`;
      const total = gb(files.reduce((a, f) => a + (f.size || 0), 0));
      $('winbody').innerHTML = h`<form id="erase" data-path="${path}"${part && h` data-season="${season}"`}${episode != null && h` data-episode="${episode}"`}>
        ${part ? h`<input type="hidden" name="what" value="files"><p>${files.length ? `Files: ${files.length}${total && ', ' + total}. They move to the trash, ${after}. The episodes are no longer monitored.` : 'There is no file here.'}</p>`
          : files.length ? h`${way('all', 'Title and files', `Files: ${files.length}${total && ', ' + total}. The whole folder goes to the trash, ${after}.`, true)}${way('files', 'Files only', 'The title stays in the library but is no longer monitored.')}${way('title', 'Only the title from Ransackarr', 'The files stay on the disk.')}`
            : h`<input type="hidden" name="what" value="all"><p>The title is removed from the library. It has no video there, anything left in its folder goes to the trash.</p>`}
        ${loading && h`<p class="small no">It is downloading right now. The download will be cancelled and deleted.</p>`}
        ${seeds && h`<label class="switch"><span class="grow"><span class="strong">Stop seeding too</span><span class="small sub">Deletes the torrent and its downloaded files.</span></span><input type="checkbox" role="switch" name="seeding"></label>`}
        ${!part && h`<label class="switch"><span class="grow"><span class="strong">Do not add again from lists</span><span class="small sub">Import lists will skip this title. You can change it in settings.</span></span><input type="checkbox" role="switch" name="exclude" checked></label>`}
        <div class="acts tools"><button class="pill danger"${part && !files.length && new Html(' disabled')}>Delete</button><button type="button" class="pill soft" data-close>Cancel</button></div><p class="small" role="status"></p></form>`;
    } catch (e) { if (me === opened) $('winbody').innerHTML = h`<p class="no">${e.message}</p>`; }
  };
  const eraseTitle = (f) => {
    const d = new FormData(f), out = f.querySelector('[role=status]'), b = f.querySelector('.danger'), what = d.get('what'), kind = f.dataset.path.split('/')[0];
    b.disabled = true; out.className = 'small sub'; out.textContent = 'Deleting…';
    send('DELETE', 'library/' + f.dataset.path, { what, seeding: d.has('seeding'), exclude: what !== 'files' && d.has('exclude'), ...(f.dataset.season && { season: +f.dataset.season }), ...(f.dataset.episode && { episode: +f.dataset.episode }) }).then((r) => {
      $('win').close(); more.text = '';
      toast(what === 'files' ? 'The files are in the trash' : r.files ? 'Title deleted, the files are in the trash' : 'Title deleted');
      if (what === 'files' || location.hash === '#cleanup') show(true); else location.hash = kind === 'movie' ? 'movies' : 'series';
    }, (e) => { b.disabled = false; out.className = 'small no'; out.textContent = e.message; });
  };
  // The download progress right at the title. It refreshes by itself.
  const progress = (qu, own) => { const live = new Map(qu.live.map((x) => [x.hash.toLowerCase(), x])), l = qu.downloads.filter(own); return l.length > 0 && h`<section class="card block"><h2>Downloading</h2>${l.map((x) => { const t = live.get(x.hash.toLowerCase()); return h`<div class="rel"><div class="grow"><div class="strong">${x.season == null ? x.name : ep(x.season, null)}</div>${x.season != null && h`<div class="small sub">${x.name}</div>`}${speed(t)}${x.problem && h`<div class="small no">${x.problem}</div>`}</div></div>`; })}</section>`; };
  const speed = (t) => { if (!t) return h`<div class="small sub">Waiting for the torrent client</div>`; const done = Math.floor(t.progress * 100); return h`<div class="bar" style="margin:8px 0"><i style="width:${done}%"></i></div><div class="small sub">${join(done + ' %', t.progress < 1 && t.dlspeed > 0 && (t.dlspeed / 1e6).toLocaleString('en-GB', { maximumFractionDigits: 1 }) + ' MB/s', t.progress < 1 && t.eta > 0 && t.eta < 8640000 && 'remaining ' + Math.ceil(t.eta / 60) + ' min', t.progress >= 1 && 'being saved to the library', gb(t.size))}</div>`; };
  const noQueue = { live: [], downloads: [], seeding: [], waiting: [] };
  const liveQueue = async (busy) => { if (!busy) return noQueue; cache.delete('queue'); return api('queue').catch(() => noQueue); };
  let opened = 0;
  const addForm = (x) => h`<section class="card"><h2>Add to the library</h2><form id="add" data-kind="${x.kind}" data-id="${x.tmdb_id}">
    <fieldset><legend>Quality</legend>${Object.entries(QUALITY).map(([k, t]) => h`<label class="check"><input type="radio" name="quality" value="${k}"${k === '1080p' && new Html(' checked')}>${t}</label>`)}</fieldset>
    <fieldset><legend>Audio</legend><label class="check"><input type="checkbox" name="dub" checked>Require audio: ${heard()}</label></fieldset>
    ${rootField(x.kind)}${x.kind === 'movie' && h`<fieldset><legend>Monitoring</legend>${watchField}</fieldset>`}
    ${x.kind === 'series' && h`<fieldset><legend>What to monitor</legend><select name="follow" aria-label="What to monitor">${choices(FOLLOW, 'all')}<option value="">Select seasons</option></select></fieldset><fieldset class="seasons"><legend>Monitored seasons</legend>${x.seasons.map((s) => h`<label class="check"><input type="checkbox" name="season" value="${s.number}"${s.number > 0 && new Html(' checked')}>${s.number ? 'Season ' + s.number : 'Specials'} <span class="sub">(${s.episodes})</span></label>`)}</fieldset>`}
    <div class="acts"><button class="pill blue" value="find">Add and search</button><button class="pill soft">Just add</button></div><p id="addmsg" role="status"></p></form></section>`;
  // The window for adding: a TMDB search, picking and settings without leaving the page.
  const adder = (kind) => h`<div class="title"><h1>${kind === 'movie' ? 'Movies' : 'Series'}</h1><div class="acts"><button class="pill blue" data-adder="${kind}">+ Add<span class="far"> ${kind === 'movie' ? T('movie') : T('series')}</span></button><button class="pill soft" data-pickstart>Select<span class="far"> several</span></button><button class="pill soft" data-scan="${kind}">Check<span class="far"> disk</span></button></div></div>`;
  // At the top a small choice of the state, the detailed overview is below the list as in Radarr.
  const chooser = (names, states, now, kind) => h`<div class="pick"><select data-filterby aria-label="Show by status">${choices({ all: `All (${states.length})`, ...Object.fromEntries(Object.entries(names).map(([k, t]) => [k, `${t} (${states.filter((x) => x === k).length})`])) }, now)}</select>${sorter(kind)}</div>`;
  let after = null;
  const openAdd = (kind, text = '') => {
    opened++;
    $('wintitle').textContent = kind === 'movie' ? 'Add movie' : 'Add series';
    $('winsub').textContent = '';
    $('winbody').innerHTML = h`<input id="addq" type="search" data-kind="${kind}" value="${text}" placeholder="Name in any language" aria-label="Title name" autocomplete="off"><div id="addout" aria-live="polite"></div>`;
    if (!$('win').open) $('win').showModal();
    $('addq').focus();
    if (text) findNew();
  };
  const findNew = () => {
    const { value, dataset: { kind } } = $('addq'), text = value.trim(), me = ++opened;
    const put = (html) => { if (me === opened && $('addout')) $('addout').innerHTML = html; };
    if (text.length < 2) return put('');
    setTimeout(async () => {
      if (me !== opened) return;
      put(h`<p class="sub">Searching…</p>`);
      try {
        const found = (await api('search?all=true&q=' + encodeURIComponent(text))).filter((x) => x.kind === kind);
        put(h`${found.length ? found.map((x) => h`<button class="hit" data-pick="${x.tmdb_id}" data-kind="${kind}" data-text="${text}">${x.poster ? h`<img src="${size(x.poster, 'w154')}" alt="">` : h`<span class="art"></span>`}<span class="grow"><span class="strong">${x.title}</span> <span class="sub">${x.year}</span>${x.library_id && h` <span class="small yes">in the library</span>`}<span class="small sub lines">${x.overview}</span></span></button>`) : h`<p class="sub">Nothing found.</p>`}`);
      } catch (err) { put(h`<p>${err.message}</p>`); }
    }, 350);
  };
  const pickNew = async (kind, id, text) => {
    const me = ++opened, back = h`<button class="link" data-adder="${kind}" data-text="${text}">‹ Back to results</button>`;
    const put = (html) => { if (me === opened) { $('winbody').innerHTML = html; $('win').scrollTop = 0; } };
    put(h`${back}<p class="sub" role="status">Loading…</p>`);
    try {
      const { meta: x, library_id } = await api(`tmdb/${kind}/${id}`);
      put(h`${back}<div class="picked">${x.poster && h`<img src="${size(x.poster, 'w185')}" alt="">`}<div class="grow"><h3>${x.title}</h3>${x.local_title && h`<p class="strong">${x.local_title}</p>`}<p class="small sub">${join(x.year, x.runtime && x.runtime + ' min', x.genres.join(', '))}</p><p class="small">${x.overview}</p></div></div>${library_id ? h`<a class="pill blue" href="#${kind === 'movie' ? T('movie') : 'show'}-${library_id}">Already in the library, open</a>` : addForm(x)}`);
    } catch (err) { put(h`${back}<p>${err.message}</p>`); }
  };
  const preview = async (kind, id) => {
    const { meta: x, library_id } = await api(`tmdb/${kind}/${id}`);
    const own = library_id && h`<a class="pill" href="#${kind === 'movie' ? T('movie') : 'show'}-${library_id}">Already in the library</a>`;
    return h`${head(x, x, x.genres, x.runtime, own)}<div class="pad page">${!library_id && addForm(x)}${people(x)}${crew(x)}${similar(x)}</div>`;
  };

  // The order in the library, separate for movies and series. Without a choice the alphabet from the server stays.
  const SORT = { title: 'By name', year: 'Newest release', added: 'Recently added', size: 'Largest' };
  const sortOf = (kind) => { const s = store.get('sort-' + kind); return SORT[s] ? s : 'title'; };
  const sorter = (kind) => h`<select data-sortby="${kind}" aria-label="Sort">${choices(SORT, sortOf(kind))}</select>`;
  const sorted = (list, kind) => {
    const by = sortOf(kind);
    return by === 'title' ? list : [...list].sort((a, b) => by === 'added' ? (b.added || '').localeCompare(a.added || '') : (b[by] || 0) - (a[by] || 0));
  };

  // The hero images on Overview: recently added movies and series, the first one is the newest and the others go randomly.
  const SLIDES = 10, SLIDE_S = 10, reel = { key: '', list: [], at: 0, age: 0, stop: false, turn: 0 };
  const slidesOf = (movies, data) => {
    const by = seasonsOf(data);
    return [...movies.filter((m) => m.has_file).map((m) => ({ kind: 'movie', id: m.id, title: m.title, year: m.year, quality: m.quality, art: m.fanart, added: m.added || '' })),
      ...data.series.filter((s) => (by[s.id] || []).some((x) => x.have)).map((s) => ({ kind: 'show', id: s.id, title: s.title, year: s.year, art: s.art || s.fanart, added: s.added || '' }))]
      .filter((x) => x.art).sort((a, b) => b.added.localeCompare(a.added)).slice(0, SLIDES);
  };
  const shuffled = (list) => { const a = [...list]; for (let i = a.length - 1; i > 0; i--) { const j = Math.floor(Math.random() * (i + 1)); [a[i], a[j]] = [a[j], a[i]]; } return a; };
  const setReel = (list) => {
    const key = list.map((x) => x.kind + x.id).join();
    if (key !== reel.key) Object.assign(reel, { key, list: [list[0], ...shuffled(list.slice(1))], at: 0, age: 0 });
    return h`<section class="hero" id="reel" data-key="${key}"></section>`;
  };
  const slideText = (x) => h`<h1>${x.title}</h1><p>${join(x.kind === 'movie' ? 'Recently added movie' : 'Recently added series', x.year, x.quality)}</p><a class="pill" href="#${x.kind}-${x.id}">${x.kind === 'movie' ? 'Show movie' : 'Show series'}</a>`;
  const slideImage = (x) => { const t = document.createElement('div'); t.innerHTML = backdrop(x.art); return t.firstElementChild; };
  const calm = matchMedia('(prefers-reduced-motion: reduce)');
  const drawDots = () => { for (const b of document.querySelectorAll('#reel [data-slide]')) b.setAttribute('aria-pressed', +b.dataset.slide === reel.at); };
  const drawReel = () => {
    const box = $('reel');
    if (!box) return;
    const x = reel.list[reel.at];
    reel.age = 0; reel.turn++;
    box.innerHTML = h`${backdrop(x.art)}<div class="pad"><div class="slide">${slideText(x)}</div>${reel.list.length > 1 && h`<div class="dots">${reel.list.map((y, i) => h`<button data-slide="${i}" aria-label="${y.title}"></button>`)}${!calm.matches && h`<button data-reelstop aria-label="Stop the slideshow" aria-pressed="${reel.stop}"><svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor" aria-hidden="true"><path d="${reel.stop ? 'M7 4L20 12L7 20Z' : 'M6 4H10V20H6ZM14 4H18V20H14Z'}"/></svg></button>`}</div>`}</div>`;
    drawDots();
  };
  // A new image is shown only when it is fully loaded. Until then the previous one stays.
  const slideTo = async (at) => {
    const box = $('reel'), mine = ++reel.turn, x = reel.list[at], img = slideImage(x);
    reel.age = 0;
    try { await img.decode(); } catch { if (mine === reel.turn) reel.at = at; return; }
    if (mine !== reel.turn || !box.isConnected) return;
    const old = [...box.querySelectorAll(':scope > img')], text = box.querySelector('.slide');
    reel.at = at; reel.age = 0;
    img.className = 'fade'; old.at(-1).after(img); img.getBoundingClientRect(); img.classList.remove('fade');
    text.classList.add('fade'); drawDots();
    setTimeout(() => { if (text.isConnected && mine === reel.turn) text.innerHTML = slideText(x); text.classList.remove('fade'); }, calm.matches ? 0 : 400);
    setTimeout(() => old.forEach((o) => o.remove()), calm.matches ? 0 : 1500);
  };
  // After the last one the order is shuffled again, the same title does not come twice in a row.
  const slideNext = () => {
    if (reel.at + 1 < reel.list.length) return slideTo(reel.at + 1);
    const last = reel.list[reel.at];
    reel.list = shuffled(reel.list);
    if (reel.list[0] === last) reel.list.push(reel.list.shift());
    document.querySelectorAll('#reel [data-slide]').forEach((b, i) => b.setAttribute('aria-label', reel.list[i].title));
    return slideTo(0);
  };
  setInterval(() => {
    const box = $('reel');
    if (!box || reel.list.length < 2 || reel.stop || calm.matches || document.hidden || $('win').open || box.querySelector(':focus-visible') || (matchMedia('(hover: hover)').matches && box.matches(':hover'))) return;
    if (++reel.age >= SLIDE_S) slideNext();
  }, 1000);

  const showCard = (s, seasons = []) => {
    const have = seasons.reduce((a, x) => a + x.have, 0), total = seasons.reduce((a, x) => a + x.total, 0);
    return h`<a class="card show" href="#show-${s.id}">${s.art || s.fanart ? pic(s.art || s.fanart, ['w780', 'w1280'], '(max-width:700px) 100vw, 480px', ' class="wide" loading="lazy"') : h`<span class="wide"></span>`}<div><div><div class="strong" style="font-size:20px">${s.title}</div><div class="sub">${join(s.year, s.status === 'ended' ? T('ended') : s.status === 'upcoming' ? 'preparing' : 'continuing')}</div></div><div class="bar"><i style="width:${pct(have, total)}%"></i></div><div class="small sub">${have} of ${total} aired episodes</div>${badge(showState(s, seasons), SHOW)}</div></a>`;
  };

  // Pairs every movie of a collection with the one in the library.
  const partsOf = (c, movies) => {
    const mine = new Map(movies.map((m) => [m.tmdb_id, m])), now = new Date().toISOString();
    const parts = c.parts.map((p) => ({ ...p, own: mine.get(p.tmdb_id), soon: !p.date || p.date > now }));
    return { ...c, parts, have: parts.filter((p) => p.own?.has_file).length, missing: parts.filter((p) => !p.own && !p.soon) };
  };
  const collection = (c, titled) => h`<section class="block"><div class="title"><div>${titled && h`<h2><a href="#collection-${c.tmdb_id}">${c.name}</a></h2>`}<p class="small sub">${c.have} of ${c.parts.length} movies</p></div>${c.missing.length > 0 && h`<button class="pill soft" data-fill="${c.tmdb_id}">Add missing (${c.missing.length})</button>`}</div><div class="shelf">${c.parts.map((p) => p.own ? card('movie', p.own, movieSub(p.own)) : h`<div class="absent">${card('addmovie', { id: p.tmdb_id, title: p.title, poster: p.poster }, h`${p.year && h`${p.year}<br>`}${dot(p.soon ? 'soon' : 'skipped')}${p.soon ? (p.date ? 'in cinemas ' + day(p.date) : 'not released') : 'not in your library'}`)}</div>`)}</div></section>`;
  const openFill = async (id) => {
    const [all, movies] = await Promise.all([api('collections'), api('movies')]), c = partsOf(all.find((x) => x.tmdb_id === +id), movies);
    opened++;
    $('wintitle').textContent = c.name; $('winsub').textContent = 'Add missing movies';
    $('winbody').innerHTML = h`<form id="fill"><fieldset><legend>Movies</legend>${c.missing.map((p) => h`<label class="check"><input type="checkbox" name="film" value="${p.tmdb_id}" checked>${p.title} <span class="sub">${p.year}</span></label>`)}</fieldset>
      <fieldset><legend>Quality</legend>${Object.entries(QUALITY).map(([k, t]) => h`<label class="check"><input type="radio" name="quality" value="${k}"${k === '1080p' && new Html(' checked')}>${t}</label>`)}</fieldset>
      <fieldset><legend>Audio</legend><label class="check"><input type="checkbox" name="dub" checked>Require audio: ${heard()}</label></fieldset>
      ${rootField('movie')}<fieldset><legend>Monitoring</legend>${watchField}</fieldset>
      <p class="small sub">Automation downloads monitored movies when it is on. You can search for them yourself on the movie page.</p><div class="acts"><button class="pill blue">Add selected</button></div><p class="small" role="status"></p></form>`;
    if (!$('win').open) $('win').showModal();
  };
  const fill = async (form) => {
    const out = form.querySelector('[role=status]'), b = form.querySelector('button'), data = new FormData(form), ids = data.getAll('movie').map(Number), bad = [];
    if (!ids.length) { out.className = 'small no'; out.textContent = 'Pick at least one movie'; return; }
    b.disabled = true; out.className = 'small sub';
    for (const [i, id] of ids.entries()) {
      out.textContent = `Adding ${i + 1} of ${ids.length}…`;
      try { await send('POST', 'add', { kind: 'movie', tmdb_id: id, quality: data.get('quality'), dub: data.has('dub'), monitored: data.has('monitored'), ...(data.get('root') && { root: data.get('root') }) }); form.querySelector(`[name=film][value="${id}"]`).disabled = true; } catch (e) { bad.push(e.message); }
    }
    b.disabled = false;
    if (bad.length) { out.className = 'small no'; out.textContent = `Could not add: ${bad.length}. ${bad[0]}`; } else { $('win').close(); toast(ids.length === 1 ? 'Movie added' : `Movies added: ${ids.length}`); }
    show(true);
  };

  const when = (s) => { const d = new Date(s * 1000), left = Math.round(s - Date.now() / 1000), a = Math.abs(left); if (a < 60) return left < 0 ? 'just now' : 'within a minute'; if (a < 3600) return left < 0 ? `${Math.round(a / 60)} min ago` : `in ${Math.round(a / 60)} min`; return d.toLocaleString('en-GB', { day: 'numeric', month: 'numeric', hour: '2-digit', minute: '2-digit' }); };
  const SOURCE = { trending: 'TMDB, trending now', popular: 'TMDB, popular', top_rated: 'TMDB, top rated', tmdb: 'TMDB list', trakt: 'Trakt list', plex: 'My Plex Watchlist' };
  // Scoring rules.
  const SPOKEN = { en: T('English'), cs: 'Czech', sk: 'Slovak', de: 'German', es: 'Spanish', fr: 'French', it: 'Italian', pl: 'Polish', hu: 'Hungarian' };
  const WHAT = { word: 'Word in the name', language: 'Audio language', codec: 'Codec', hdr: 'Video', group: 'Group' };
  const VALUES = { language: SPOKEN, codec: { hevc: 'HEVC (H.265)', 'h.264': 'AVC (H.264)' }, hdr: { hdr: 'HDR', dv: 'Dolby Vision', sdr: 'no HDR' } };
  const ruleValue = (what, value) => VALUES[what] ? h`<select data-r="value" aria-label="Value">${choices(VALUES[what], value.toLowerCase())}</select>` : h`<input data-r="value" value="${value}" aria-label="Value" placeholder="e.g. REMUX" autocomplete="off">`;
  const ruleRow = (r) => h`<div class="pick rule"><select data-r="what" aria-label="What is scored">${choices(WHAT, r.what)}</select><span class="slot">${ruleValue(r.what, r.value)}</span><input data-r="points" type="number" min="-1000" max="1000" step="1" value="${r.points}" aria-label="Points"><button type="button" class="pill soft" data-droprule aria-label="Remove rule">✕</button></div>`;
  const saveRules = (f) => {
    const out = f.querySelector('[role=status]'), rules = [...f.querySelectorAll('.rule')].map((x) => Object.fromEntries([...x.querySelectorAll('[data-r]')].map((i) => [i.dataset.r, i.dataset.r === 'points' ? Math.round(Number(i.value)) : i.value.trim()])));
    send('PUT', 'settings', { rules }).then(() => { out.className = 'small sub'; out.textContent = 'Saved'; }, (e) => { out.className = 'small no'; out.textContent = e.message; });
  };
  // Editing a profile: arrows change the order, a checked one is allowed.
  const openProfile = async (id) => {
    const d = await api('profiles'), p = d.profiles.find((x) => x.id === id) || { name: '', allowed: ['1080-bluray', '1080-web'], cutoff: '1080-web', min_score: 0 }, name = Object.fromEntries(d.tiers);
    const order = [...p.allowed, ...d.tiers.map((t) => t[0]).filter((t) => !p.allowed.includes(t))];
    opened++;
    $('wintitle').textContent = id ? 'Edit profile' : 'New profile'; $('winsub').textContent = '';
    $('winbody').innerHTML = h`<form id="profile" data-id="${id}"><div class="fields"><label class="field">Name<input name="name" value="${p.name}" maxlength="40" autocomplete="off" required></label><label class="field">Cutoff, no upgrades beyond it<select name="cutoff">${choices(name, p.cutoff)}</select></label><label class="field">Minimum points from scoring<input name="min_score" type="number" step="1" value="${p.min_score}"></label></div>
      <h3 class="dayline">Allowed qualities, best on top</h3><div id="tiers">${order.map((t) => h`<div class="tier" data-tier="${t}"><label class="check grow"><input type="checkbox"${p.allowed.includes(t) && new Html(' checked')}>${name[t]}</label><button type="button" class="link" data-move="-1" aria-label="Shift ${name[t]} up">↑</button><button type="button" class="link" data-move="1" aria-label="Shift ${name[t]} down">↓</button></div>`)}</div>
      <div class="acts tools"><button class="pill blue">Save</button></div><p class="small" role="status"></p></form>`;
    if (!$('win').open) $('win').showModal();
  };
  const putProfiles = async (list) => { await send('PUT', 'profiles', list); await loadProfiles(); };
  const saveProfile = async (f) => {
    const out = f.querySelector('[role=status]'), all = (await api('profiles')).profiles, allowed = [...f.querySelectorAll('.tier')].filter((x) => x.querySelector('input').checked).map((x) => x.dataset.tier);
    const p = { id: f.dataset.id || 'p' + Date.now().toString(36), name: f.elements.namedItem('name').value.trim(), allowed, cutoff: f.elements.namedItem('cutoff').value, min_score: Math.round(Number(f.elements.namedItem('min_score').value)) };
    try { await putProfiles(f.dataset.id ? all.map((x) => x.id === p.id ? p : x) : [...all, p]); $('win').close(); toast('Profile saved'); show(true); } catch (e) { out.className = 'small no'; out.textContent = e.message; }
  };
  const openList = async (id) => {
    const l = (await api('lists')).lists.find((x) => x.id === +id) || { name: '', kind: 'movie', source: 'trending', value: '', quality: '1080p', dub: true, follow: 'all', limit: 20, enabled: true };
    opened++;
    $('wintitle').textContent = +id ? 'Edit list' : 'Add list'; $('winsub').textContent = '';
    $('winbody').innerHTML = h`<form id="listform" class="fields" data-id="${id}"><label class="field">Name<input name="name" value="${l.name}" maxlength="60" autocomplete="off" required></label><label class="field">Type<select name="kind">${choices({ movie: 'Movies', series: 'Series' }, l.kind)}</select></label><label class="field">Source<select name="source">${choices(SOURCE, l.source)}</select></label>
      <label class="field where">List<input name="value" value="${l.value}" placeholder="list address" autocomplete="off"></label><label class="field">How many titles to take from the top<input name="limit" type="number" min="1" max="200" step="1" value="${l.limit}"></label><label class="field">Quality<select name="quality">${choices(QUALITY, l.quality)}</select></label><label class="field what">What to monitor<select name="follow">${choices(FOLLOW, l.follow)}</select></label>
      <div class="wide"><label class="check"><input type="checkbox" name="dub"${l.dub && new Html(' checked')}>Require audio: ${heard()}</label> <label class="check"><input type="checkbox" name="enabled"${l.enabled && new Html(' checked')}>On</label></div>
      <p class="small sub">Added titles will be monitored. If automation is on, they also start downloading.</p><div class="acts"><button class="pill blue">Save</button></div><p class="small" role="status"></p></form>`;
    if (!$('win').open) $('win').showModal();
  };
  const saveList = (f) => {
    const d = new FormData(f), out = f.querySelector('[role=status]');
    send('POST', 'lists', { id: +f.dataset.id, ...Object.fromEntries(['name', 'kind', 'source', 'value', 'quality', 'follow'].map((k) => [k, d.get(k).trim()])), limit: Math.round(Number(d.get('limit'))), dub: d.has('dub'), enabled: d.has('enabled') }).then(() => { $('win').close(); toast('List saved'); show(true); }, (e) => { out.className = 'small no'; out.textContent = e.message; });
  };

  const VIEWS = {
    async overview() {
      const [o, movies, data] = await Promise.all([api('overview'), api('movies'), api('series')]), slides = slidesOf(movies, data);
      const recent = movies.filter((m) => m.has_file).sort((a, b) => (b.added || '').localeCompare(a.added || ''));
      return h`${slides.length > 0 && setReel(slides)}
      <div class="pad page">${!slides.length && h`<h1>Overview</h1>`}${!movies.length && h`<p>The library is empty. Add a title, or load what you already have on disk in Movies and Series with Check.</p>`}
      <div id="playing"></div><section class="block"><h2>Recently added</h2><div class="shelf">${recent.slice(0, 20).map((m) => card('movie', m))}</div></section>
      <div class="cards"><section class="card"><h2>Coming up</h2>${o.upcoming.length ? o.upcoming.map((u) => h`<a class="row" href="#${u.kind === 'movie' ? T('movie') : 'show'}-${u.id}"><span>${shortDay(u.date)}</span><div><div class="strong">${u.title}</div><div class="small sub">${ep(u.season, u.number) || 'Movie'}</div></div></a>`) : h`<p class="sub">Nothing is scheduled.</p>`}</section>
      <section class="card"><h2>Recent activity</h2>${events(o.history, true)}</section></div></div>`;
    },
    async movies() {
      const all = await api('movies'), states = all.map(movieState), now = filter['#movies'] || 'all';
      const found = sorted(all.filter((m, i) => now === 'all' || states[i] === now), 'movie'), n = all.filter((m) => m.has_file).length, on = all.filter((m) => m.monitored).length;
      return h`<div class="pad page">${adder('movie')}${chooser(MOVIE, states, now, 'movie')}<div class="grid">${found.map((m) => card('movie', m, movieSub(m)))}</div>${!found.length && h`<p class="sub">No movie matches the selection.</p>`}<section class="foot">${legend(MOVIE, states, now)}<p class="small sub">${join(`Movies: ${all.length}`, `files: ${n}`, `monitored: ${on}`, `unmonitored: ${all.length - on}`, 'total ' + (gb(all.reduce((a, m) => a + (m.size || 0), 0)) || '0 GB'))}</p></section></div>`;
    },
    async series() {
      const data = await api('series'), by = seasonsOf(data), states = data.series.map((s) => showState(s, by[s.id] || [])), now = filter['#series'] || 'all';
      const found = sorted(data.series.filter((s, i) => now === 'all' || states[i] === now).map((s) => ({ ...s, size: (by[s.id] || []).reduce((a, x) => a + (x.size || 0), 0) })), 'series'), sum = (k) => data.seasons.reduce((a, x) => a + x[k], 0);
      return h`<div class="pad page">${adder('series')}${chooser(SHOW, states, now, 'series')}<div class="cards">${found.map((s) => showCard(s, by[s.id]))}</div>${!found.length && h`<p class="sub">No series matches the selection.</p>`}<section class="foot">${legend(SHOW, states, now)}<p class="small sub">${join(`Series: ${data.series.length}`, `aired episodes: ${sum('total')}`, `files: ${sum('have')}`, 'total ' + (gb(sum('size')) || '0 GB'))}</p></section></div>`;
    },
    async search() {
      const need = plain(q.value.trim());
      const [movies, data] = await Promise.all([api('movies'), api('series')]);
      const by = seasonsOf(data), m = need ? movies.filter((x) => has(x, need)) : [], s = need ? data.series.filter((x) => has(x, need)) : [];
      return h`<div class="pad page"><h1>Searching</h1>${!need ? h`<p class="sub">Type the name of a movie or series.</p>` : !m.length && !s.length && h`<p class="sub">Nothing found in the library.</p>`}${m.length > 0 && h`<h2>Movies in the library</h2><div class="grid">${m.map((x) => card('movie', x, movieSub(x)))}</div>`}${s.length > 0 && h`<h2>Series in the library</h2><div class="cards">${s.map((x) => showCard(x, by[x.id]))}</div>`}<section id="more" class="block" aria-live="polite">${need && more.text === q.value.trim() && more.html}</section></div>`;
    },
    async movie(id) {
      const { movie: m, versions, history, plays, meta: x, media } = await api('movies/' + id), qu = await liveQueue(m.queued);
      return h`${head(m, x, list(m.genres), m.runtime, tools('movie', m, x))}
      <div class="pad page">${progress(qu, (d) => d.movie_id === m.id)}<div class="cards"><section class="card"><h2>File</h2><p class="state">${badge(movieState(m))}${movieState(m) === 'soon' && m.release_date && h` <span class="sub">Available from ${day(m.release_date)}</span>`}</p>${m.file ? h`<div class="row"><span>Quality</span><div>${m.quality}</div></div><div class="row"><span>Languages</span><div>${langs(list(m.languages))}</div></div>${fileInfo(media[m.file])}<div class="row"><span>Size</span><div>${gb(m.size)}</div></div><div class="row"><span>Location</span><div><code>${m.path}/${m.file}</code></div></div>${versions.map((v) => h`<div class="row"><span>Another version</span><div><div>${join(v.quality, gb(v.size), langs(list(v.languages)))}</div>${media[v.file] && h`<div class="small sub">${videoText(media[v.file])}</div>`}<code>${v.file}</code></div><button class="link" data-dropver="${m.id}" data-file="${v.file}">To trash</button></div>`)}` : h`<p class="sub">The movie is not in the library yet.</p>`}${watched(plays)}${x?.collection && h`<div class="row"><span>Collection</span><div><a class="strong" href="#collection-${x.collection.tmdb_id}">${x.collection.name}</a></div></div>`}${change('movie', m)}</section>
      <section class="card"><h2>History</h2>${events(history, false)}</section></div>${people(x)}${crew(x)}${similar(x)}</div>`;
    },
    async show(id) {
      const { series: s, episodes, plays, meta: x, media } = await api('series/' + id), qu = await liveQueue(episodes.some((e) => e.queued));
      const by = new Map(), now = new Date().toISOString();
      for (const e of episodes) { if (!by.has(e.season)) by.set(e.season, []); by.get(e.season).push(e); }
      return h`${head(s, x, list(s.genres), null, tools('series', s, x))}
      <div class="pad page">${progress(qu, (d) => d.series_id === s.id)}<section class="card"><h2>What to search for</h2>${watched(plays)}${change('series', s)}</section><section class="card">${[...by].map(([n, list_]) => h`<details data-keep="s${n}"><summary><span>${n ? 'Season ' + n : 'Specials'}</span><span class="sub small">${list_.filter((e) => e.has_file).length} of ${list_.length}</span></summary><div class="acts tools">${list_.some((e) => !e.has_file && e.air_date && e.air_date <= now) && h`<button class="pill soft" data-find='${JSON.stringify({ kind: 'series', id: s.id, season: n })}'>Search missing</button>`}${list_.some((e) => e.has_file) && h`<button class="pill soft" data-find='${JSON.stringify({ kind: 'series', id: s.id, season: n, all: true })}'>Other versions of the season</button>`}<button class="pill soft" data-watch="series/${s.id}" data-season="${n}" data-on="${list_.every((e) => e.monitored)}">${list_.every((e) => e.monitored) ? 'Stop monitoring the season' : 'Monitor the season'}</button>${list_.some((e) => e.has_file) && h`<button class="pill soft" data-delete="series/${s.id}" data-title="${s.title}" data-part="${n}">Delete files</button>`}</div>${list_.map((e) => h`<div class="row"><span>Episode ${e.number}</span><div><div class="strong">${e.title}</div><div class="small sub">${dot(epState(e, s, now))}${e.queued ? 'Downloading' : e.has_file ? join(e.quality, media[e.file] && videoText({ ...media[e.file], width: 0 }), langs(list(e.languages)), e.seen && 'watched ' + day(e.seen * 1000)) : !e.air_date ? 'Date unknown' : e.air_date > now ? 'Coming out ' + day(e.air_date) : e.monitored ? 'Missing, searched for' : 'Missing, unmonitored'}</div></div>${(e.has_file || (e.air_date && e.air_date <= now)) && h`<button class="link" data-find='${JSON.stringify({ kind: 'series', id: s.id, season: n, episode: e.number, all: e.has_file })}'>${e.has_file ? 'Other versions' : 'Search'}</button>`}${e.has_file && h`<button class="link" data-delete="series/${s.id}" data-title="${s.title}" data-part="${n}" data-episode="${e.number}" aria-label="Delete ${ep(n, e.number)}">Delete</button>`}</div>`)}</details>`)}</section>${people(x)}${crew(x)}${similar(x)}</div>`;
    },
    async collections() {
      const [all, movies] = await Promise.all([api('collections'), api('movies')]), now = filter['#collections'] || 'open';
      const sets = all.map((c) => partsOf(c, movies)).sort((a, b) => a.name.localeCompare(b.name, 'sk')), open_ = sets.filter((c) => c.missing.length);
      const shown = now === 'open' ? open_ : sets;
      return h`<div class="pad page"><h1>Collections</h1><p class="sub">Movie collections you already have something from. Missing movies are faded.</p>${sets.length > 0 && seg('collections', { open: `Incomplete (${open_.length})`, all: `All (${sets.length})` }, now)}${shown.map((c) => collection(c, true))}${!shown.length && h`<p class="sub">${sets.length ? 'No collection is missing anything.' : 'Collections are still loading, try again in a few minutes.'}</p>`}</div>`;
    },
    async collection(id) {
      const [all, movies] = await Promise.all([api('collections'), api('movies')]), c = all.find((x) => x.tmdb_id === +id);
      if (!c) throw new Error('This collection is not loaded yet, try again in a few minutes.');
      return h`<section class="hero">${c.fanart && backdrop(c.fanart)}<div class="pad"><h1>${c.name}</h1><p>${c.overview}</p></div></section><div class="pad page">${collection(partsOf(c, movies), false)}<p><a class="link" href="#collections">‹ All collections</a></p></div>`;
    },
    addmovie: (id) => preview('movie', id),
    addshow: (id) => preview('series', id),
    async calendar() {
      const p = await api('plan'), by = new Map();
      for (const u of p.upcoming) { const k = day(u.date); if (!by.has(k)) by.set(k, []); by.get(k).push(u); }
      const link = (u) => `#${u.kind === 'movie' ? T('movie') : 'show'}-${u.id}`;
      return h`<div class="pad page"><div class="title"><h1>Calendar</h1><button class="pill soft" data-ical>Add to phone</button></div><div class="cards"><section class="card"><h2>Coming out</h2>${by.size ? [...by.values()].map((l) => h`<div class="row"><span>${shortDay(l[0].date)}</span><div>${l.map((u) => h`<a class="cal" href="${link(u)}"><span class="strong">${u.title}</span> <span class="small sub">${ep(u.season, u.number) || 'Movie'}</span></a>`)}</div></div>`) : h`<p class="sub">Nothing is scheduled.</p>`}</section>
      <section class="card"><h2>Missing</h2>${p.missing.length ? p.missing.map((m) => h`<div class="row"><span>${m.kind === 'movie' ? 'Movie' : 'Season ' + m.season}</span><div><a class="strong" href="${link(m)}">${m.title}</a>${m.kind === 'series' && h`<div class="small sub">${m.count} of ${m.total} episodes</div>`}</div></div>`) : h`<p class="sub">Nothing monitored is missing.</p>`}</section></div></div>`;
    },
    async downloads() {
      cache.delete('queue'); cache.delete('overview');
      const d = await api('queue');
      const live = Object.fromEntries(d.live.map((x) => [x.hash.toLowerCase(), x]));
      const item = (x) => { const t = live[x.hash]; return h`<div class="rel"><div class="grow"><a class="strong" href="#${x.movie_id ? 'movie' : 'show'}-${x.movie_id || x.series_id}">${join(x.title, ep(x.season, null))}</a><div class="small sub">${x.name}</div><div class="small sub">${x.seed ? 'It will seed after the download' : 'The torrent is deleted once saved to the library'}</div>${t ? speed(t) : h`<div class="small sub">Not found in the torrent client</div>`}${x.problem && h`<div class="small no">${x.problem}</div>`}${t && t.progress < 1 && (t.state === 'error' || t.state === 'missingFiles' ? h`<div class="small no">The torrent client reports an error. Check the free disk space.</div>` : x.stalled && h`<div class="small no">No progress for more than a day.</div>`)}</div>${(x.problem || !t || t.progress < 1) && h`<div class="acts">${t && t.progress < 1 && h`<button class="pill soft" data-other="${x.hash}">Try another version</button>`}${x.problem && t?.progress >= 1 && h`<button class="pill blue" data-assign="${x.hash}"${x.movie_id && new Html(' data-movie="1"')}>Assign files</button>`}${x.problem && h`<button class="pill soft" data-retry="${x.hash}">Try again</button>`}${(x.problem || !t) && h`<button class="pill soft" data-forget="${x.hash}">Remove from the list</button>`}</div>`}</div>`; };
      const mineHash = new Set([...d.downloads, ...d.seeding].map((x) => x.hash.toLowerCase())), foreign = d.live.filter((x) => !mineHash.has(x.hash.toLowerCase()));
      const seeds = d.problem ? [] : d.seeding.filter((x) => live[x.hash]);
      return h`<div class="pad page"><h1>Downloads</h1>${d.problem && h`<section class="card"><p class="strong">${d.problem}</p></section>`}${!d.configured && h`<section class="card block"><p class="strong">The torrent client is not connected yet</p><p class="sub">Fill in the address and sign-in in settings.</p><a class="pill blue" href="#settings-downloading">Open settings</a></section>`}${d.downloads.length > 0 && h`<section class="card">${d.downloads.map(item)}</section>`}${d.configured && !d.problem && !d.downloads.length && h`<p class="sub">Nothing is downloading.</p>`}${d.waiting.length > 0 && h`<section class="card"><h2>Waiting for a better version</h2>${d.waiting.map((w) => h`<div class="rel"><div class="grow"><a class="strong" href="#${w.kind === 'movie' ? T('movie') : 'show'}-${w.id}">${join(w.title, w.season >= 0 && ep(w.season, null))}</a><div class="small sub">Found so far: ${w.name}</div><div class="small sub">Will be downloaded ${when(w.until)}</div></div><div class="acts"><button class="pill soft" data-nowait="${w.kind}/${w.id}/${w.season}">Download now</button><button class="pill soft" data-stopwait="${w.kind}/${w.id}/${w.season}">Cancel</button></div></div>`)}</section>`}${seeds.length > 0 && h`<section class="card"><h2>Seeding</h2><p class="sub">These files are already in the library. Stopping deletes the torrent and its downloaded files, the library stays.</p>${seeds.map((x) => { const t = live[x.hash]; return h`<div class="rel"><div class="grow"><a class="strong" href="#${x.movie_id ? 'movie' : 'show'}-${x.movie_id || x.series_id}">${join(x.title, ep(x.season, null))}</a><div class="small sub">${x.name}</div><div class="small sub">${join('ratio ' + t.ratio.toLocaleString('en-GB', { maximumFractionDigits: 2 }), 'uploaded ' + (gb(t.uploaded) || '0 GB'), Math.floor(t.seeding_time / 3600) + ' h', gb(t.size))}</div>${goal(x, t)}</div><button class="pill soft" data-stop="${x.hash}">Stop and delete</button></div>`; })}</section>`}${foreign.length > 0 && h`<section class="card"><details data-keep="foreign"><summary><span>Other torrents in the category</span><span class="sub small">${foreign.length}</span></summary><p class="sub">Someone added them directly in the torrent client. Once assigned to a title, they are saved to the library.</p>${foreign.map((t) => h`<div class="rel"><div class="grow"><div class="strong">${t.name}</div>${t.progress < 1 ? speed(t) : h`<div class="small sub">${gb(t.size)}</div>`}</div><button class="pill soft" data-claim="${t.hash}" data-name="${t.name}">Assign to a title</button></div>`)}</details></section>`}</div>`;
    },
    async stats() {
      cache.delete('stats');
      const d = await api('stats'), DAY = 86400000, now = new Date(), midnight = (t) => { const x = new Date(t); x.setHours(0, 0, 0, 0); return x; };
      if (!d) return h`<div class="pad page"><h1>Statistics</h1><section class="card block"><p class="strong">The watching history is not loaded yet</p><p class="sub">It is read from Plex and Jellyfin. Connect one of them in settings and leave “Show what was watched” on.</p><a class="pill blue" href="#settings-players">Open settings</a></section></div>`;
      const span = filter['#stats'] || '30', since = midnight((d.since || now / 1000) * 1000), start = span === 'all' ? since : new Date(Math.max(since, midnight(now - (span - 1) * DAY)));
      const inside = (at) => at * 1000 >= start, plays = d.plays.filter((p) => inside(p[0])), streams = d.streams.filter((s) => inside(s.at));
      const names = new Map(d.titles.map(([m, id, t]) => [m + '/' + id, t])), films = plays.filter((p) => p[1]).length;
      // Days, weeks or months, so that the columns stay readable.
      const total = Math.round((midnight(now) - start) / DAY) + 1, unit = total <= 31 ? 'day' : total <= 217 ? 'week' : 'month';
      const head = (t) => { const x = midnight(t); if (unit === 'week') x.setDate(x.getDate() - (x.getDay() + 6) % 7); if (unit === 'month') x.setDate(1); return x; };
      const next = (x) => { const y = new Date(x); if (unit === 'month') y.setMonth(y.getMonth() + 1); else y.setDate(y.getDate() + (unit === 'week' ? 7 : 1)); return y; };
      const cols = []; for (let x = head(start); x <= now; x = next(x)) cols.push({ x, a: 0, b: 0 });
      const at = new Map(cols.map((c) => [+c.x, c]));
      for (const p of plays) { const c = at.get(+head(p[0] * 1000)); if (c) c[p[1] ? 'a' : 'b']++; }
      const short = (x) => x.toLocaleDateString('en-GB', unit === 'month' ? { month: 'short', year: '2-digit' } : { day: 'numeric', month: 'numeric' });
      const label = (x) => unit === 'week' ? short(x) + ' – ' + short(new Date(next(x) - DAY)) : short(x);
      const every = Math.ceil(cols.length / 6), week = Array.from({ length: 7 }, (_, i) => ({ name: new Date(2024, 0, 1 + i).toLocaleDateString('en-GB', { weekday: 'short' }), a: 0 })), hours = Array.from({ length: 24 }, (_, i) => ({ name: i + ':00', tick: i % 6 ? '' : i + ':00', a: 0 }));
      for (const p of plays) { const t = new Date(p[0] * 1000); week[(t.getDay() + 6) % 7].a++; hours[t.getHours()].a++; }
      // Columns with one scale. Every value is in the table below the chart too.
      const chart = (list, title, first, second) => {
        const most = Math.max(...list.map((c) => c.a + (c.b || 0)), 1), step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000].find((s) => s * 4 >= most) || most, top = Math.ceil(most / step) * step, grid = Array.from({ length: top / step + 1 }, (_, i) => i * step);
        return h`<div class="chart" role="img" aria-label="${title}"><div class="scale">${grid.map((g) => h`<i style="bottom:${g / top * 100}%"><b>${g}</b></i>`)}</div><div class="cols">${list.map((c) => h`<div class="col" data-tip="${c.name}" data-a="${c.a}"${second && new Html(` data-b="${+c.b}"`)} data-first="${first}" data-second="${second || ''}">${c.b > 0 && h`<i class="two" style="height:${c.b / top * 100}%"></i>`}${c.a > 0 && h`<i class="one" style="height:${c.a / top * 100}%"></i>`}<span>${c.tick ?? c.name}</span></div>`)}</div></div>
        <details class="other" data-keep="${title}"><summary><span>Show as a table</span></summary><table><tr><th></th><th>${first}</th>${second && h`<th>${second}</th>`}</tr>${list.filter((c) => c.a + (c.b || 0) > 0).map((c) => h`<tr><td>${c.name}</td><td>${c.a}</td>${second && h`<td>${c.b}</td>`}</tr>`)}</table></details>`;
      };
      const best = (movie, list = plays.filter((p) => p[1] === movie).map((p) => p[2])) => { const n = new Map(); for (const id of list) n.set(id, (n.get(id) || 0) + 1); return [...n].sort((a, b) => b[1] - a[1]); };
      const top = (movie) => { const l = best(movie).slice(0, 10); return l.length ? l.map(([id, n]) => h`<a class="rank" href="#${movie ? T('movie') : 'show'}-${id}"><span>${names.get(movie + '/' + id)}</span><b>${n}</b><i class="${movie ? 'one' : 'two'}" style="width:${n / l[0][1] * 100}%"></i></a>`) : h`<p class="sub">Nothing was played in this period.</p>`; };
      const converted = streams.filter((s) => s.how.video), audio = streams.filter((s) => !s.how.video && s.how.audio).length, plain = streams.length - converted.length - audio, share = (n) => Math.round(n / streams.length * 100) + '%';
      const groups = new Map(); for (const s of converted) { const k = [s.movie + '/' + s.id, both(side(s.how.source), side(s.how.target || {}))].join('|'); groups.set(k, { s, n: (groups.get(k)?.n || 0) + 1, subs: (groups.get(k)?.subs || 0) + s.how.subtitles }); }
      const tile = (name, n) => h`<div><b>${n}</b><span class="small sub">${name}</span></div>`;
      return h`<div class="pad page"><h1>Statistics</h1><div class="legend" role="group" aria-label="Period">${Object.entries({ 7: '7 days', 30: '30 days', 365: '1 year', all: 'Everything' }).map(([k, t]) => h`<button data-period="${k}" aria-pressed="${k === span}">${t}</button>`)}</div>
      <section class="card tiles">${tile('Plays', plays.length)}${tile('Movies', films)}${tile('Episodes', plays.length - films)}${tile('Different titles', new Set(plays.map((p) => p[1] + '/' + p[2])).size)}</section>
      <section class="card"><h2>Plays over time</h2><p class="small keys"><span><i class="one"></i><span>Movies</span></span><span><i class="two"></i><span>Episodes</span></span></p>${chart(cols.map((c, i) => ({ ...c, name: label(c.x), tick: i % every ? '' : short(c.x) })), T('Plays over time'), 'Movies', 'Episodes')}</section>
      <div class="cards"><section class="card"><h2>By day of the week</h2>${chart(week, T('By day of the week'), 'Plays')}</section><section class="card"><h2>By hour</h2>${chart(hours, T('By hour'), 'Plays')}</section></div>
      <div class="cards"><section class="card"><h2>Most played movies</h2>${top(true)}</section><section class="card"><h2>Most played series</h2>${top(false)}</section></div>
      <section class="card"><h2>How it was played</h2>${streams.length ? h`<div class="split">${plain > 0 && h`<i class="three" style="flex:${plain}"></i>`}${audio > 0 && h`<i class="five" style="flex:${audio}"></i>`}${converted.length > 0 && h`<i class="four" style="flex:${converted.length}"></i>`}</div>
        <p class="small keys"><span><i class="three"></i><span>Played directly</span>: ${plain} (${share(plain)})</span>${audio > 0 && h`<span><i class="five"></i><span>Only the sound converted</span>: ${audio} (${share(audio)})</span>`}<span><i class="four"></i><span>Converted</span>: ${converted.length} (${share(converted.length)})</span></p>
        ${groups.size > 0 && h`<h3>Converted titles</h3>${[...groups.values()].sort((a, b) => b.n - a.n).slice(0, 15).map(({ s, n, subs }) => h`<div class="rel"><div class="grow"><a class="strong" href="#${s.movie ? T('movie') : 'show'}-${s.id}">${names.get(s.movie + '/' + s.id)}</a><div class="small sub">${both(side(s.how.source), side(s.how.target || {}))}${subs > 0 && h`, <span>because of subtitles</span>`}</div></div><b>${n}×</b></div>`)}`}` : h`<p>Nothing recorded in this period yet.</p>`}
        <p class="small sub">Servers do not keep these details, Ransackarr notes them down while something is playing.</p></section>
      ${d.since && h`<p class="small sub">The watching history begins on ${day(d.since * 1000)}.</p>`}</div>`;
    },
    async cleanup() {
      cache.delete('cleanup');
      const c = await api('cleanup'), link = (x) => `#${x.kind === 'movie' ? T('movie') : 'show'}-${x.id}`;
      if (!c) return h`<div class="pad page"><h1>Clean up</h1><section class="card block"><p class="strong">The watching history is not loaded yet</p><p class="sub">It is read from Plex and Jellyfin. Connect one of them in settings and leave “Show what was watched” on.</p><a class="pill blue" href="#settings-players">Open settings</a></section></div>`;
      const row = (x) => h`<div class="rel"><div class="grow"><a class="strong" href="${link(x)}">${x.title}</a><div class="small sub">${join(x.kind === 'movie' ? 'Movie' : 'TV series', x.year, gb(x.size) || 'less than 0.1 GB', x.last ? 'last watched on ' + day(x.last * 1000) : 'never watched', 'downloaded on ' + day(x.fresh * 1000))}</div></div><div class="acts">${x.kept ? h`<button class="pill soft" data-unkeep="${x.kind}/${x.id}">Suggest again</button>` : h`<button class="pill soft" data-keeptitle="${x.kind}/${x.id}">Keep</button><button class="pill soft" data-delete="${x.kind}/${x.id}" data-title="${x.title}">Delete</button>`}</div></div>`;
      const idle = c.titles.filter((x) => !x.kept), kept = c.titles.filter((x) => x.kept);
      return h`<div class="pad page"><h1>Clean up</h1><p class="sub">Titles nobody has watched or downloaded for a long time, the largest first. Nothing is deleted by itself.</p>
      <section class="card"><label class="field">Not watched for<select data-idle>${choices({ 1: '1 month', 3: '3 months', 6: '6 months', 12: '1 year', 24: '2 years', ...(![1, 3, 6, 12, 24].includes(c.months) && { [c.months]: `months: ${c.months}` }) }, String(c.months))}</select></label>${c.since && h`<p class="small sub">The watching history begins on ${day(c.since * 1000)}.</p><p class="small sub">What was watched before is not known.</p>`}</section>
      <section class="card">${idle.length ? h`<h2>${`Titles: ${idle.length}, total ${gb(idle.reduce((a, x) => a + x.size, 0)) || 'less than 0.1 GB'}`}</h2>${idle.map(row)}` : h`<p class="sub">Nothing to clean up. You can choose a shorter time.</p>`}</section>
      ${kept.length > 0 && h`<section class="card"><details data-keep="kept"><summary><span>Titles you keep</span><span class="sub small">${kept.length}</span></summary>${kept.map(row)}</details></section>`}</div>`;
    },
    async status() {
      loadHealth();
      return h`<div class="pad page"><div class="title"><h1>Status</h1><button class="pill soft" data-health>Check again</button></div><div id="health">${healthView()}</div></div>`;
    },
    async events() {
      cache.delete('events'); const now = filter['#events'] || 'all', path = 'events' + (now === 'all' ? '' : '?level=' + now);
      cache.delete(path);
      const d = await api(path), LEVEL = { info: 'have', warn: 'skipped', error: 'missing' }, every = (s) => s >= 86400 ? 'once a day' : s >= 3600 ? (s === 3600 ? 'every hour' : `every ${s / 3600} hours`) : `every ${s / 60} minutes`;
      let last = '';
      return h`<div class="pad page"><h1>Events</h1><section class="card"><h2>Running now</h2>${d.now.length ? d.now.map((x) => h`<div class="row"><span>${new Date(x.since * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })}</span><div class="strong">${x.text}</div></div>`) : h`<p class="sub">The server is idle, waiting for the next task.</p>`}</section>
      <section class="card"><details data-keep="tasks"><summary><span>Scheduled tasks</span><span class="sub small">${d.tasks.filter((t) => t.on).length} active</span></summary>${d.tasks.map((t) => h`<div class="row"><span>${t.on ? every(t.every) : 'turned off'}</span><div><div class="strong">${t.name}</div><div class="small sub">${join(t.last ? 'last run ' + when(t.last) : 'has not run yet', t.on && t.last && 'next ' + when(Math.max(t.last + t.every, Date.now() / 1000)))}</div></div></div>`)}</details></section>
      ${seg('events', { all: 'Everything', warn: 'Warnings and errors', error: 'Errors only' }, now)}<section class="card"><h2>Log</h2>${d.events.length ? d.events.map((e) => { const k = day(e.at * 1000), first = k !== last; last = k; return h`${first && h`<h3 class="dayline">${k}</h3>`}<div class="row event"><span>${new Date(e.at * 1000).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })}</span><div><div class="small sub">${dot(LEVEL[e.level])}${e.area}</div><div class="${e.level === 'error' && 'no'}">${e.text}</div></div></div>`; }) : h`<p class="sub">${now === 'all' ? 'Nothing yet, the log started with this version.' : 'No problems.'}</p>`}</section><p class="small sub">Records are kept for 14 days.</p></div>`;
    },
    async indexers() {
      const [s, v, mine, blocked] = await Promise.all([api('status'), api('settings'), api('trackers'), api('blocklist')]);
      return h`<div class="pad page"><div class="title"><h1>Indexers</h1><div class="acts"><button class="pill blue" data-newtracker>+ Add tracker</button></div></div>
      <section class="card"><h2>Trackers</h2>${mine.length ? mine.map((t) => h`<div class="rel" data-tracker="${t.id}"><label class="switch grow"><input type="checkbox" role="switch" data-trackeron="${t.id}" aria-label="Search on ${t.name}"${t.enabled && new Html(' checked')}><span class="grow"><span class="strong">${t.name}</span><span class="small sub">${t.url}</span><span class="small ${t.problem ? 'no' : 'sub'}" role="status">${t.problem || (t.enabled ? 'On' : 'Off')}</span></span></label><div class="acts"><button class="pill soft" data-trytracker="${t.id}" data-name="${t.name}">Test</button><button class="pill soft" data-edittracker="${t.id}">Edit</button><button class="pill soft" data-stats="${t.id}" data-name="${t.name}">History</button><button class="pill soft" data-droptracker="${t.id}">Remove</button></div></div>`) : h`<p class="sub">None yet. Pick one from the same list Prowlarr uses.</p>`}</section>
      ${v.use_prowlarr && v.prowlarr_url && v.prowlarr_api_key && h`<section class="card block"><h2>Prowlarr</h2><p class="sub">Prowlarr is searched too. Change it in <a class="link" href="#settings-sources">settings</a>.</p></section>`}
      <section class="card"><h2>Automation</h2><p class="sub">You can also run both tasks yourself. “Check latest” (RSS Sync in Radarr) looks at the newest releases on the trackers and picks what you are missing. “Search missing” searches for each missing title separately.</p><div class="acts tools"><button class="pill soft" data-run="rss">Check latest</button><button class="pill soft" data-run="missing">Search missing</button></div><p class="small sub" id="runmsg" role="status"></p></section>
      ${blocked.length > 0 && h`<section class="card"><h2>Blocked</h2>${blocked.map((b) => h`<div class="rel"><div class="grow">${b.title}</div><button class="pill soft" data-unblock="${b.guid}">Allow</button></div>`)}</section>`}<section class="card block"><h2>Try a name</h2><form id="try"><label class="hide" for="name">Release name</label><input id="name" value="Dune: Part One (2021)(CZ/EN)[2160p][HDR/DV][HEVC]" autocomplete="off"><button class="pill blue">Parse</button></form><div id="out" aria-live="polite"></div></section></div>`;
    },
    async welcome() {
      const [s, v, mine] = await Promise.all([api('status'), api('settings'), api('trackers')]), ids = Object.keys(STEPS), at = Math.min(+store.get('stage') || 0, ids.length - 1), [name, text, draw] = STEPS[ids[at]], last = at === ids.length - 1;
      return h`<div class="pad page"><p class="small sub">Step ${at + 1} of ${ids.length}</p><h1>${name}</h1><p class="sub">${text}</p>${draw(v, s, mine)}<div class="acts tools">${at > 0 && h`<button class="pill soft" data-stage="${at - 1}">Back</button>`}${last ? h`<button class="pill blue" data-stage="end">Open Ransackarr</button>` : h`<button class="pill blue" data-stage="${at + 1}">Continue</button><button class="pill soft" data-stage="end">Skip the introduction</button>`}</div></div>`;
    },
    async settings(part) {
      if (!PARTS[part]) {
        const [s, v, bin, who] = await Promise.all([api('status'), api('settings'), api('trash').catch(() => []), signed()]);
        const now = {
          downloading: v.qbit_url && CLIENTS[v.torrent_client], players: [v.plex_url && 'Plex', v.jellyfin_url && 'Jellyfin'].filter(Boolean).join(', '),
          library: bin.length > 0 && `in trash: ${bin.length}`, notifications: [v.telegram_token && 'Telegram', v.ntfy_url && 'ntfy', v.mail_host && 'E-mail', v.discord_webhook && 'Discord'].filter(Boolean).join(', '), about: s.update ? `available: ${s.update.version}` : s.version,
        };
        return h`<div class="pad page"><h1>Settings</h1>${PART_GROUPS.map((g) => h`<section class="card parts"><div class="menu">${g.map((id) => h`<a href="#settings-${id}">${glyph(PARTS[id][2])}<span><b class="strong">${PARTS[id][0]}</b><small class="sub">${PARTS[id][1]}</small></span>${now[id] && h`<small class="sub tag">${now[id]}</small>`}<i aria-hidden="true">›</i></a>`)}</div></section>`)}${who && h`<section class="card"><div class="title"><div><span class="sub">Signed in as</span> <b class="strong">${who}</b></div><button class="pill soft" data-logout>Sign out</button></div></section>`}</div>`;
      }
      const [bk, s, v, bin, pr, li] = await Promise.all([api('backups').catch((e) => ({ list: [], error: e.message })), api('status'), api('settings'), api('trash').catch(() => []), api('profiles'), api('lists')]);
      const tier = Object.fromEntries(pr.tiers);
      const { sw, field, save } = kit(v);
      const cards = {
        downloading: () => h`<section class="card"><h2>Automation</h2>${sw('automation', 'Download new releases', 'Checks the latest releases every 15 minutes (RSS Sync) and downloads what you are missing.')}${sw('auto_missing', 'Search missing', 'Searches the trackers every 6 hours for older titles you are missing.')}${sw('upgrades', 'Upgrade quality', 'Also looks for a higher resolution of titles you already have.')}</section>
      <section class="card"><h2>Version choice</h2><form class="fields" data-settings>${field('min_seeders', 'Minimum seeders', 'number')}${field('max_movie_gb', 'Largest movie in GB', 'number')}${field('max_episode_gb', 'Largest episode in GB', 'number')}${field('preferred', 'Preferred words', 'text', 'e.g. HEVC, Remux')}${field('banned', 'Forbidden words', 'text', 'separated by commas')}${field('delay_hours', 'Wait for a better version (hours since release)', 'number')}${field('min_free_gb', 'Keep free on the disk in GB (0 = no limit)', 'number')}<p class="small sub">The delay applies to automation only. 0 means download at once. A version that reaches the profile cutoff is always downloaded at once.</p><p class="small sub">With less free space than this, automation stops downloading and the Status page shows an error. You can still download anything yourself.</p>${save()}</form></section>
      ${clientCard(v)}`,
        quality: () => h`${audioCard(v)}<section class="card"><div class="title"><h2>Quality profiles</h2><button class="pill soft" data-profile="">+ New profile</button></div><p class="sub">Which qualities may be downloaded and in what order. No upgrades once the cutoff is reached.</p>${pr.profiles.map((p) => h`<div class="rel"><div class="grow"><div class="strong">${p.name}</div><div class="small sub">${p.allowed.length > 4 ? `${p.allowed.slice(0, 3).map((a) => tier[a]).join(', ')} and more: ${p.allowed.length - 3}` : p.allowed.map((a) => tier[a]).join(', ')}</div><div class="small sub">${join('cutoff ' + tier[p.cutoff], p.min_score !== 0 && 'minimum points ' + p.min_score)}</div></div><div class="acts"><button class="pill soft" data-profile="${p.id}">Edit</button>${p.id !== 'any' && h`<button class="pill soft" data-dropprofile="${p.id}">Remove</button>`}</div></div>`)}</section>
      <section class="card"><h2>Version scoring</h2><p class="sub">Points are added to a version the rule matches. The gap between 1080p and 4K is about 200 points, negative points push a version down.</p><form id="rules"><div id="rulelist">${v.rules.map(ruleRow)}</div><div class="acts tools"><button type="button" class="pill soft" data-addrule>+ Add rule</button><button class="pill blue">Save</button></div><p class="small sub" role="status"></p></form></section>`,
        sources: () => h`<section class="card"><div class="title"><h2>Import lists</h2><button class="pill soft" data-list="0">+ Add list</button></div><p class="sub">New titles from them are added automatically twice a day. What you already have or excluded is skipped.</p>${li.lists.map((l) => h`<div class="rel"><div class="grow"><div class="strong">${l.name}</div><div class="small sub">${join(l.kind === 'movie' ? 'Movies' : 'Series', SOURCE[l.source], `first ${l.limit}`, QUALITY[l.quality], !l.enabled && T('disabled'))}</div>${l.problem && h`<div class="small no">${l.problem}</div>`}</div><div class="acts"><button class="pill soft" data-runlist="${l.id}">Run now</button><button class="pill soft" data-list="${l.id}">Edit</button><button class="pill soft" data-droplist="${l.id}">Remove</button></div></div>`)}
      <details class="other" data-keep="excluded"><summary><span>Excluded titles</span><span class="sub small">${li.excluded.length}</span></summary>${li.excluded.map((x) => h`<div class="rel"><div class="grow">${x.title}</div><button class="pill soft" data-allow="${x.kind}/${x.tmdb_id}">Allow</button></div>`)}${!li.excluded.length && h`<p class="sub">None.</p>`}</details>
      </section>
      <section class="card"><h2>Prowlarr</h2><p class="sub">Optional. If you already use Prowlarr, Ransackarr can search through its indexers too. Identical results are shown once.</p>${sw('use_prowlarr', 'Also search through Prowlarr', v.prowlarr_url && v.prowlarr_api_key ? 'Uses the address and key entered below.' : 'Fill in the address and API key first.')}<form class="fields" data-settings>${field('prowlarr_url', 'Address', 'url', 'http://prowlarr:9696')}${field('prowlarr_api_key', 'API key', 'password')}<p class="small sub">Find the key in Prowlarr under Settings, General, API Key. Enter it again after changing the address.</p>${save('prowlarr')}</form></section>
      <section class="card"><h2>Proxy and Cloudflare</h2><p class="sub">Optional. Only trackers with the proxy turned on in their advanced settings use it. FlareSolverr is a separate container for trackers behind Cloudflare.</p><form class="fields" data-settings>${field('proxy_url', 'Proxy address', 'password', 'socks5h://10.0.0.5:1080')}${field('flaresolverr_url', 'FlareSolverr address', 'url', 'http://flaresolverr:8191')}<div class="acts"><button class="pill blue">Save</button>${v.proxy_url && h`<button type="button" class="pill soft" data-noproxy>Remove proxy</button>`}</div><p class="small sub" role="status"></p></form></section>`,
        library: () => h`<section class="card"><h2>Library</h2>${sw('import_files', 'Save downloads to the library', 'Saves finished files to the movie or series. A replaced file goes to the trash.')}${sw('seed', 'Seed after download', 'The default, also used by automation. Off: once saved, the torrent and its downloaded files are deleted.')}<div class="switch"><span class="grow"><span class="strong">New episodes and dates</span><span class="small sub" id="newsmsg" role="status">They are refreshed once a day, just like the disk check.</span></span><button class="pill soft" data-refresh>Refresh now</button></div>${sw('rename', 'Rename downloaded files', 'New files are named by the pattern. Off keeps the original name.')}<details class="other" data-keep="pattern"><summary><span>File name pattern</span></summary><form class="fields" data-settings>${field('movie_pattern', 'Movie')}${field('episode_pattern', 'Episode')}<p class="small sub wide">You can use: <code>{title} {year} {quality} {resolution} {source} {codec} {hdr} {languages} {group}</code>, for an episode also <code>{season} {episode} {name}</code>. Anything unknown about a file disappears together with its brackets. Files you already have are renamed on the title page through Rename preview.</p>${save()}</form></details></section>
      <section class="card"><h2>Library import</h2><p class="sub">Movies and series that are on the disk but Ransackarr does not know yet.</p><div id="folders"><p class="sub">Looking at folders…</p></div><div class="acts tools"><button class="pill soft" data-browse="/">Pick another folder</button></div></section>
      <section class="card"><div class="title"><h2>Clean up</h2><a class="pill soft" href="#cleanup">Show suggestions</a></div><p class="sub">Titles nobody has watched for a long time, the largest first. You decide what to delete.</p></section>
      <section class="card"><h2>Trash</h2><p class="sub">${bin.length ? `Items: ${bin.length}, total ${gb(bin.reduce((a, x) => a + x.size, 0)) || 'less than 0.1 GB'}. A restored movie that already has another file becomes its extra version. A restored episode swaps places with the current one.` : 'The trash is empty. Replaced and removed files go here.'}</p>${bin.map((x) => h`<div class="rel"><div class="grow"><div class="strong">${x.files.map((f) => f.split('/').pop()).join(', ')}</div><div class="small sub">${join(x.files[0]?.split('/')[0], gb(x.size), 'trashed ' + day(+x.id), x.until && 'deleted on ' + day(x.until * 1000))}</div></div><div class="acts"><button class="pill soft" data-restore="${x.kind}/${x.id}">Put back</button><button class="pill soft" data-erase="${x.kind}/${x.id}">Delete for good</button></div></div>`)}<form class="fields" data-settings>${field('trash_days', 'Empty automatically after days (0 = never)', 'number')}<div class="acts"><button class="pill blue">Save</button>${bin.length > 0 && h`<button type="button" class="pill soft" data-erase="">Empty trash</button>`}</div><p class="small sub" role="status"></p></form></section>`,
        players: () => h`<section class="card" id="plex"><h2>Plex</h2>${v.plex_url ? h`<p class="sub">${v.plex_name ? 'Connected server ' + v.plex_name : v.plex_token ? 'Connected with a token' : 'Connected by address only'}. Refreshes the library after a file is saved.</p><form class="fields"><div class="row"><span>Address</span><div><code>${v.plex_url}</code></div></div><div class="acts"><button type="button" class="pill soft" data-test="plex">Test</button><button type="button" class="pill soft" data-plex="off">Disconnect</button></div><p class="small sub" role="status"></p></form>` : h`<p class="sub">Refreshes the library after a file is saved. You can connect it in three ways.</p><h3>Plex account</h3><p class="small sub">You sign in directly on the Plex page, Ransackarr never sees your password. The Watchlist works only this way.</p><div class="acts tools"><button class="pill blue" data-plex="on">Sign in with Plex</button></div><div id="plexmsg" aria-live="polite"></div><h3>Address and token</h3><form class="fields" data-settings data-again="plex">${field('plex_url', 'Address', 'url', 'http://10.0.0.5:32400')}${field('plex_token', 'Token', 'password', 'optional')}<p class="small sub">You can connect without a token when the address of Ransackarr is listed in Plex under Settings, Network, List of IP addresses and networks that are allowed without auth.</p><div class="acts"><button class="pill soft">Connect</button></div><p class="small sub" role="status"></p></form>`}</section>
      ${(v.plex_url || (v.jellyfin_url && v.jellyfin_key)) && h`<section class="card"><h2>Watching</h2>${sw('watched', 'Show what was watched', 'Reads from Plex and Jellyfin when a title was last played and how many times, everyone together. Who watched is not stored. Turning it off deletes the data.')}${v.jellyfin_url && v.jellyfin_key && h`<p class="small sub">Jellyfin remembers only the last play of each title, older ones are not counted.</p>`}</section>`}
      <section class="card"><h2>Jellyfin</h2>${v.jellyfin_url && v.jellyfin_key ? h`<p class="sub">Connected. Refreshes the library after a file is saved.</p><form class="fields"><div class="row"><span>Address</span><div><code>${v.jellyfin_url}</code></div></div><div class="acts"><button type="button" class="pill soft" data-test="jellyfin">Test</button><button type="button" class="pill soft" data-jelly="off">Disconnect</button></div><p class="small sub" role="status"></p></form>` : h`<p class="sub">Optional. Refreshes the library after a file is saved, just like Plex.</p><form class="fields" id="jelly" data-pick="login">${field('jellyfin_url', 'Address', 'url', 'http://10.0.0.5:8096')}<label class="field">Sign-in<select name="way">${choices({ login: 'Username and password', code: 'Code (Quick Connect)', key: 'API key' }, 'login')}</select></label><div data-for="login"><label class="field">Name<input name="name" autocomplete="off"></label><label class="field">Password<input name="password" type="password" autocomplete="off"></label><p class="small sub">The password is not stored. The account must be an administrator in Jellyfin.</p></div><p class="small sub" data-for="code">Ransackarr shows a code that you confirm in Jellyfin in your profile under Quick Connect. The account must be an administrator.</p><div data-for="key">${field('jellyfin_key', 'API key', 'password')}<p class="small sub">Create the key in Jellyfin under Dashboard, API Keys.</p></div><div class="acts"><button class="pill blue">Connect</button></div><p class="small sub" role="status"></p></form>`}</section>
      <section class="card"><h2>Plex and Trakt</h2><p class="sub">What you watched, how you rated it and what is on your Watchlist will be the same in both places. Watched items and ratings are never removed.</p><div id="sync"><p class="sub">Checking status…</p></div><p class="small" id="syncwhy"></p>${sw('sync_on', 'Sync every hour', 'Look at the trial run first.', true)}${sw('sync_watched', 'Watched', 'Movies and episodes, both ways.', true)}${sw('sync_ratings', 'Ratings', 'When they differ, the newer change wins. On the first run Plex takes priority.', true)}${sw('sync_watchlist', 'Watchlist', 'What you add or remove on one side also changes on the other.', true)}<details class="other" data-keep="trakt"><summary><span>Trakt Client ID</span><span class="sub small">${v.trakt_id ? 'saved' : 'not set'}</span></summary><p class="sub small">Needed for syncing and for Trakt import lists. Create one for free on trakt.tv under Settings, Your API Apps.</p><form class="fields" data-settings>${field('trakt_id', 'Client ID', 'password')}${save()}</form></details></section>`,
        appearance: () => h`<section class="card block"><h2>Appearance</h2>${seg('look', { auto: 'Automatic', light: 'Light', dark: 'Dark', aurora: 'Aurora' }, store.get('look') || 'auto')}<h3>Language</h3>${seg('lang', TONGUES, document.documentElement.lang)}</section>
      ${!matchMedia('(display-mode: standalone)').matches && h`<section class="card"><h2>On your phone</h2><p class="sub">You can add Ransackarr to your home screen, it then opens like an app. On iPhone, tap Share in Safari and choose Add to Home Screen. The phone must be on home Wi-Fi or connected through VPN.</p></section>`}`,
        notifications: () => {
          // A service that is set up can be tested and turned off, saving sends a test message at once.
          const service = (id, name, on, note, inputs) => h`<section class="card"><div class="title"><h2>${name}</h2>${on && h`<button class="pill soft" data-mute="${id}">Turn off</button>`}</div><p class="sub">${note}</p><form class="fields" data-settings data-again="${id}">${inputs}${save(on && id)}</form></section>`;
          const any = v.discord_webhook || v.telegram_token || v.ntfy_url || v.mail_host;
          return h`${any && h`<section class="card"><h2>What to send</h2>${sw('tell_grab', 'Download started', 'The name of the version being downloaded.')}${sw('tell_done', 'Added to the library', 'A movie or episode is ready to watch.')}${sw('tell_trouble', 'Problems', 'A download is stalled, a move failed, a tracker is not working or a backup is bad.')}${sw('tell_space', 'Disk', 'Space is running out or the disk is not available.')}${sw('tell_version', 'New version', 'A new Ransackarr version is out.')}</section>`}
          ${service('telegram', 'Telegram', v.telegram_token, 'Create a bot with @BotFather in Telegram, copy its token here and write the bot any message. The chat is then found by itself.', h`${field('telegram_token', 'Bot token', 'password', '123456:ABC…')}${v.telegram_token && field('telegram_chat', 'Chat number', 'text', 'Found by itself after a message to the bot')}`)}
          ${service('ntfy', 'ntfy', v.ntfy_url, 'Notifications on a phone without an account, from ntfy.sh or your own server. Choose a topic nobody can guess, whoever knows it can read it.', h`${field('ntfy_url', 'Address with the topic', 'password', 'https://ntfy.sh/my-topic')}${field('ntfy_token', 'Token', 'password', 'optional')}`)}
          ${service('mail', 'E-mail', v.mail_host, 'Sent through your mail server. Gmail and similar services need an app password, not the usual one.', h`${field('mail_host', 'Mail server', 'text', 'smtp.example.com')}${field('mail_port', 'Port', 'number')}<label class="field">Encryption<select name="mail_security">${choices({ starttls: 'STARTTLS (587)', tls: 'TLS (465)', none: 'None, only without a password' }, v.mail_security)}</select></label>${field('mail_user', 'Username', 'text', 'optional')}${field('mail_password', 'Password', 'password', 'optional')}${field('mail_from', 'From', 'text', 'ransackarr@example.com')}${field('mail_to', 'To', 'text', 'you@example.com')}`)}
          ${service('discord', 'Discord', v.discord_webhook, 'Create a webhook in the channel settings under Integrations.', field('discord_webhook', 'Webhook address', 'password'))}`;
        },
        access: () => h`<section class="card"><div id="account"><p class="sub">Loading…</p></div><details class="other" data-keep="nets"><summary><span>Proxy and domain</span></summary><div class="row"><span>Proxy</span><div>${s.trusted_proxies.length ? h`<code>${s.trusted_proxies.join(', ')}</code>` : 'No trusted proxy'}</div></div><p class="small sub">Changed in the container settings: RANSACKARR_TRUSTED_PROXIES and RANSACKARR_HOSTS.</p></details></section>`,
        backups: () => h`<section class="card"><div class="title"><h2>Backups</h2><button class="pill soft" data-backup>Back up now</button></div><p class="sub">The whole database including settings and tracker sign-ins. Video files are not in it. ${bk.dir && h`It contains sign-ins, so it cannot be downloaded from the browser. Find it on the server in <code>${bk.dir}</code>.`}</p>${bk.error && h`<p class="no">${bk.error}</p>`}${bk.list.length > 0 && h`<details class="other" data-keep="backups"><summary><span>Saved backups</span><span class="sub small">${bk.list.length}</span></summary>${bk.list.map((x) => h`<div class="rel"><div class="grow"><div class="strong">${new Date(x.date).toLocaleString('en-GB', { day: 'numeric', month: 'numeric', year: 'numeric', hour: '2-digit', minute: '2-digit' })}</div><div class="small sub">${join(REASON[x.reason], x.version === '0.0.0' ? 'version older than 0.8' : 'version ' + x.version, (x.size / 1e6).toLocaleString('en-GB', { maximumFractionDigits: 1 }) + ' MB')}</div></div><div class="acts"><button class="pill soft" data-checkbackup="${x.name}">Verify</button><button class="pill soft" data-restorebackup="${x.name}">Restore</button><button class="pill soft" data-dropbackup="${x.name}">Delete</button></div></div>`)}</details>`}<form class="fields" data-settings>${field('backup_days', 'Back up every … days (0 = never)', 'number')}${field('backup_keep', 'Automatic backups to keep', 'number')}${field('backup_copy', 'Folder for a second copy', 'text', 'optional')}<p class="small sub">Every backup is copied there too, ideally on another disk. Ransackarr must see the folder, in Unraid add it through Edit, Add another Path. The copy also contains tracker sign-ins.</p>${save()}</form></section>`,
        about: () => h`<section class="card"><h2>Title data</h2><p>${s.tmdb ? 'TMDB is connected.' : 'The TMDB token is missing, adding does not work.'}</p>${tmdbForm(v)}<p class="sub small">This product uses the TMDB API but is not endorsed or certified by TMDB. Missing episode data is supplied by <a class="link" href="https://www.tvmaze.com" target="_blank" rel="noopener noreferrer">TVmaze</a> (CC BY-SA).</p></section>
      <section class="card"><h2>About</h2><div class="row"><span>Version</span><div>Ransackarr ${s.version}</div></div>${s.update && h`<div class="row"><span>New</span><div class="strong">New version available: ${s.update.version}</div></div>`}<div class="row"><span>Developer</span><div>MJMProject</div></div><div class="row"><span>Source code</span><div><a class="link" href="https://github.com/Muftinko/ransackarr" target="_blank" rel="noopener noreferrer">GitHub</a></div></div>${kit(v).sw('update_check', 'Check for new versions', 'Asks GitHub once a day. Nothing is updated by itself.')}<div class="fields"><div class="acts"><button class="pill soft" data-test="version">Check now</button><button class="pill soft" data-news>What is new</button><button class="pill soft" data-stage="0">Show the introduction</button></div><p class="small sub" role="status"></p></div></section>`,
      };
      return h`<div class="pad page"><h1>${PARTS[part][0]}</h1>${cards[part]()}</div>`;
    },
  };

  // Parts of forms shared by the settings and the introduction. v are the settings from the server.
  const kit = (v) => {
      const sw = (k, name, text, off) => h`<label class="switch"><span class="grow"><span class="strong">${name}</span><span class="small sub">${text}</span></span><input type="checkbox" role="switch" data-set="${k}"${v[k] && !off && new Html(' checked')}${off && new Html(' disabled')}></label>`;
      const field = (k, name, type = 'text', hint = '') => h`<label class="field">${name}<input name="${k}" type="${type}" value="${type === 'password' ? '' : Array.isArray(v[k]) ? v[k].join(', ') : v[k]}" placeholder="${type === 'password' && v[k] ? 'Saved, fill in only to change it' : hint}" autocomplete="off"${type === 'number' && new Html(' min="0" step="any"')}></label>`;
      const save = (t) => h`<div class="acts"><button class="pill blue">Save</button>${t && h`<button type="button" class="pill soft" data-test="${t}">Test</button>`}</div><p class="small sub" role="status"></p>`;
      return { sw, field, save };
  };
  const TONGUES = { sk: 'Slovenčina', en: 'English', de: 'Deutsch', it: 'Italiano', es: 'Español' };
  const clientCard = (v) => { const { field, save } = kit(v); return h`<section class="card"><h2>Torrent client</h2><form class="fields" data-settings data-pick="${v.torrent_client === 'qbittorrent' ? 'qbittorrent-' + v.qbit_auth : v.torrent_client}"><label class="field">Program<select name="torrent_client">${choices(CLIENTS, v.torrent_client)}</select></label>${field('qbit_url', 'Address', 'url', 'http://10.0.0.5:8080')}<div data-for="qbittorrent"><label class="field">Sign-in<select name="qbit_auth">${choices({ key: 'API key', password: 'Username and password' }, v.qbit_auth)}</select></label></div><div data-for="qbittorrent-key">${field('qbit_api_key', 'API key', 'password', 'qbt_…')}<p class="small sub">Create the API key in qBittorrent in the web interface settings. Enter it again after changing the address.</p></div><div data-for="qbittorrent-password transmission utorrent">${field('qbit_user', 'Name')}</div><div data-for="qbittorrent-password transmission utorrent deluge">${field('qbit_password', 'Password', 'password')}</div><p class="small sub" data-for="deluge">Enter the address of the web interface, usually on port 8112. The Label plugin must be enabled in Deluge.</p><p class="small sub" data-for="utorrent">Turn on the web interface in uTorrent under Advanced, Web UI.</p>${field('qbit_category', 'Category')}${field('torrent_path', 'Downloads folder as the client names it', 'text', '/downloads')}<p class="small sub">Change it only when the client saves somewhere other than /downloads.</p>${save('qbit')}</form></section>`; };
  const audioCard = (v) => h`<section class="card"><h2>Audio languages</h2><p class="sub">Versions in these languages are preferred, the first one the most. For every title you can also require one of them. A version without a stated language counts as English.</p><form class="fields" data-settings>${['First choice', 'Second choice', 'Third choice'].map((name, i) => h`<label class="field">${name}<select name="audio">${choices(i ? { '': '—', ...SPOKEN } : SPOKEN, v.audio[i] || '')}</select></label>`)}<div class="acts"><button class="pill blue">Save</button></div><p class="small sub" role="status"></p></form></section>`;
  const tmdbForm = (v) => h`<form class="fields" data-settings data-again="tmdb">${kit(v).field('tmdb_token', 'API Read Access Token', 'password')}<p class="small sub">The token is free. Create an account on themoviedb.org, open Settings, API and copy the long API Read Access Token. <a class="link" href="https://www.themoviedb.org/settings/api" target="_blank" rel="noopener noreferrer">Open TMDB</a></p><div class="acts"><button class="pill blue">Save</button></div><p class="small sub" role="status"></p></form>`;

  // The introduction on the first start. Every step can be skipped and changed later in the settings.
  const STEPS = {
    language: ['Welcome', 'Ransackarr finds, downloads and sorts your movies and series. A few steps and it is ready. Anything you skip can be set later in Settings.', (v) => h`<section class="card block"><h2>Language</h2>${seg('lang', TONGUES, document.documentElement.lang)}</section>${audioCard(v)}`],
    tmdb: ['Title data', 'Names, posters and descriptions come from TMDB. Titles cannot be added without it.', (v, s) => h`<section class="card"><h2>TMDB</h2>${s.tmdb && h`<p class="strong">TMDB is connected.</p>`}${tmdbForm(v)}</section>`],
    client: ['Torrent client', 'Ransackarr sends downloads to it. Both must see the same downloads folder.', (v) => clientCard(v)],
    library: ['Library', 'Where your movies and series are and what happens to finished downloads.', (v, s) => { const { sw } = kit(v); return h`<section class="card"><h2>Folders</h2>${s.roots.map((r) => h`<div class="row"><span>${r.kind === 'movie' ? 'Movies' : 'Series'}</span><div><code>${r.path}</code></div></div>`)}<p class="small sub">These are the folders inside the container. You choose what they lead to in the container settings.</p></section><section class="card"><h2>Finished downloads</h2>${sw('import_files', 'Save downloads to the library', 'Saves finished files to the movie or series. A replaced file goes to the trash.')}${sw('seed', 'Seed after download', 'The default, also used by automation. Off: once saved, the torrent and its downloaded files are deleted.')}${sw('rename', 'Rename downloaded files', 'New files are named by the pattern. Off keeps the original name.')}</section>`; }],
    trackers: ['Trackers', 'This is where Ransackarr searches. Add the ones you have an account on, or a public one.', (v, s, mine) => { const { sw } = kit(v); return h`<section class="card"><div class="title"><h2>Trackers</h2><button class="pill blue" data-newtracker>+ Add tracker</button></div>${mine.length ? mine.map((t) => h`<div class="rel"><div class="grow"><div class="strong">${t.name}</div><div class="small sub">${t.url}</div></div></div>`) : h`<p class="sub">None yet. Pick one from the same list Prowlarr uses.</p>`}</section><section class="card"><h2>Automation</h2>${sw('automation', 'Download new releases', 'Checks the latest releases every 15 minutes (RSS Sync) and downloads what you are missing.')}${sw('auto_missing', 'Search missing', 'Searches the trackers every 6 hours for older titles you are missing.')}</section>`; }],
    done: ['All set', 'These are optional, you can come back to them at any time.', () => h`<section class="card parts"><div class="menu">${['library', 'players', 'notifications', 'access', 'backups'].map(partLink)}</div></section>`],
  };
  const partLink = (id) => h`<a href="#settings-${id}">${glyph(PARTS[id][2])}<span><b class="strong">${PARTS[id][0]}</b><small class="sub">${PARTS[id][1]}</small></span><i aria-hidden="true">›</i></a>`;

  // Parts of the settings: the name, what is in them and an icon.
  const PARTS = {
    downloading: ['Downloads', 'Automation, version selection, torrent client', 'M12 4V15M7 10L12 15L17 10M4 20H20'],
    quality: ['Quality and languages', 'Audio languages, profiles, version scoring', 'M12 3L14.8 9L21 9.7L16.4 14L17.7 20.5L12 17.2L6.3 20.5L7.6 14L3 9.7L9.2 9Z'],
    sources: ['Sources and lists', 'Import lists, Prowlarr, proxy', 'M8 6H20M8 12H20M8 18H20M4 6H4.01M4 12H4.01M4 18H4.01'],
    library: ['Library', 'Saving, file names, import, trash', 'M3 6H9L11 8H21V19H3Z'],
    players: ['Plex, Jellyfin and Trakt', 'Library refresh, watched and ratings', 'M4 5H20V19H4ZM10 9L15 12L10 15Z'],
    appearance: ['Appearance and language', 'Colours, language, app on your phone', 'M12 3A9 9 0 1 0 12 21ZM12 3A9 9 0 0 1 12 21'],
    notifications: ['Notifications', 'Telegram, ntfy, e-mail and Discord', 'M6 17V11A6 6 0 0 1 18 11V17L20 19H4ZM10 21H14'],
    access: ['Account and access', 'Password, passkey, networks without a password', 'M6 11H18V20H6ZM8 11V8A4 4 0 0 1 16 8V11'],
    backups: ['Backups', 'Backing up and restoring the database', 'M12 8V12L15 14M4 12A8 8 0 1 0 7 6L4 8M4 4V8H8'],
    about: ['About', 'Version, news, title data', 'M12 3A9 9 0 1 0 12 21A9 9 0 1 0 12 3M12 11V16M12 8H12.01'],
  };
  const PART_GROUPS = [['downloading', 'quality', 'sources'], ['library', 'players'], ['appearance', 'notifications'], ['access', 'backups', 'about']];
  const CLIENTS = { qbittorrent: 'qBittorrent', transmission: 'Transmission', deluge: 'Deluge', utorrent: 'uTorrent' };
  // In a form with a choice only the fields that belong to it stay.
  const pickFields = (f) => { for (const x of f.querySelectorAll('[data-for]')) x.hidden = !x.dataset.for.split(' ').some((w) => w === f.dataset.pick || w === f.dataset.pick.split('-')[0]); };

  // The account, passkeys and signed-in devices.
  const drawAccount = async () => {
    if (!$('account')) return;
    const a = await api('account'), many = a.passkeys.length, domain = a.domains.includes(a.host);
    if (!$('account')) return;
    const toggle = (k, name, text, on, off) => h`<label class="switch"><span class="grow"><span class="strong">${name}</span><span class="small sub">${text}</span></span><input type="checkbox" role="switch" data-access="${k}"${on && new Html(' checked')}${off && new Html(' disabled')}></label>`;
    const form = (t) => h`<form class="fields" id="accountform"><label class="field">Name<input name="name" autocomplete="username" autocapitalize="none" value="${a.name || ''}" required></label><label class="field">Password, at least 10 characters<input name="password" type="password" autocomplete="new-password" minlength="10" required></label><div class="acts"><button class="pill blue">${t}</button></div><p class="small sub" role="status"></p></form>`;
    const devices = a.sessions.length > 0 && h`<h3>Signed-in devices</h3>${a.sessions.map((x) => h`<div class="rel"><div class="grow"><div class="strong">${x.name || 'Unknown device'}</div><div class="small sub">${join(x.current && 'this device', x.ip, when(x.seen))}</div></div><button class="pill soft" data-session="${x.id}">Revoke</button></div>`)}`;
    nets = a.networks;
    const kept = $('oldpass')?.value || '';
    const confirm = a.name && !a.free && h`<label class="field">Current password<input id="oldpass" type="password" autocomplete="current-password" value="${kept}"></label><p class="small sub">Needed to change the account, networks or passkeys and to turn on outside access.</p>`;
    // A suggestion for the home network: the range the page is open from right now.
    const mine = /^(\d+\.\d+\.\d+)\.\d+$/.exec(a.ip)?.[1];
    const networks = h`<h3>Networks without a password</h3><p class="small sub">${a.fixed.length + nets.length ? 'No sign-in is needed from these networks. Anywhere else a password or passkey is required.' : 'None, the password is required everywhere. Add a network whose devices you all trust, such as your home network or VPN.'}</p>${a.fixed.map((n) => h`<div class="rel"><div class="grow"><code>${n}</code><div class="small sub">from the container settings</div></div></div>`)}${nets.map((n) => h`<div class="rel"><div class="grow"><code>${n}</code></div><button class="pill soft" data-dropnet="${n}">Remove</button></div>`)}<form class="fields" id="netform"><label class="field">Add a network<input name="net" value="${mine && !a.free ? mine + '.0/24' : ''}" placeholder="192.168.1.0/24" autocomplete="off" autocapitalize="none" required></label><div class="acts"><button class="pill soft">Add</button></div></form><p class="small sub">Your address is now ${a.ip}. Do not add the Docker network or the address of your router, anyone could get in through them.</p>`;
    $('account').innerHTML = !a.local ? h`<p class="sub">You are signed in from outside. The account can only be changed from the home network.</p>${devices}<div class="acts tools"><button class="pill soft" data-logout>Sign out</button></div>`
      : !a.name ? h`<p class="sub">You have no account yet, so only networks without a password can get in.</p>${form('Create account')}${networks}`
        : h`${confirm}${networks}<h3>Internet</h3>${toggle('outside', 'Access from outside', a.domains.length ? 'Signing in will also work from the internet. After turning this on, check over mobile data that it is really required.' : 'First set the domain in the RANSACKARR_HOSTS variable and a proxy with HTTPS.', a.outside, !a.domains.length && !a.outside)}${toggle('password', 'Allow the password from outside', many ? 'Off: from outside only a passkey works, which is safer.' : 'It can be turned off once you add a passkey.', a.password, !many)}
        <h3>Passkey</h3>${a.passkeys.map((x) => h`<div class="rel"><div class="grow"><div class="strong">${x.name || 'Unknown device'}</div><div class="small sub">${join(x.host, x.used ? 'last run ' + when(x.used) : 'not used yet')}</div></div><button class="pill soft" data-dropkey="${x.id}">Remove</button></div>`)}<p class="small sub">${domain && window.PublicKeyCredential ? 'Sign in with Face ID, Touch ID or a PIN instead of a password.' : 'A passkey can only be added on a domain with HTTPS, not on an IP address.'}</p><div class="acts tools"><button class="pill blue" data-key="add"${(!domain || !window.PublicKeyCredential) && new Html(' disabled')}>Add a passkey</button></div>${devices}
        <details class="other"><summary><span>Change the name or password</span></summary><p class="small sub">All other devices and phone calendars will be signed out.</p>${form('Save')}${a.fixed.length + nets.length > 0 && h`<div class="acts tools"><button class="pill soft" data-dropaccount>Delete the account</button></div>`}</details>${!a.free && h`<div class="acts tools"><button class="pill soft" data-logout>Sign out</button></div>`}`;
  };
  let nets = [];
  const old = () => $('oldpass')?.value || '';
  const saveNets = (list) => send('PUT', 'account/networks', { list, old: old() }).then(() => { toast('Saved'); drawAccount(); }, (err) => toast(err.message));
  const keyAdd = async () => {
    try {
      const o = await send('POST', 'account/passkey/start', { old: old() });
      const c = await navigator.credentials.create({ publicKey: {
        challenge: bytes(o.challenge), rp: { id: o.rpId, name: 'Ransackarr' }, user: { id: bytes(o.user), name: o.name, displayName: o.name },
        pubKeyCredParams: [-7, -8, -257].map((alg) => ({ type: 'public-key', alg })), excludeCredentials: o.have.map((id) => ({ type: 'public-key', id: bytes(id) })),
        authenticatorSelection: { residentKey: 'required', requireResidentKey: true, userVerification: 'required' }, attestation: 'none',
      } });
      const x = c.response;
      await send('POST', 'account/passkey', { id: c.id, client: packed(x.clientDataJSON), auth: packed(x.getAuthenticatorData()), key: packed(x.getPublicKey()), alg: x.getPublicKeyAlgorithm() });
      toast('The passkey is added');
    } catch (e) { toast(e.name === 'NotAllowedError' ? 'Adding was cancelled' : e.name === 'InvalidStateError' ? 'This device already has a passkey' : e.message); }
    drawAccount();
  };

  // The seeding goal from the tracker settings. Meeting one is enough.
  const goal = (x, t) => {
    if (x.goal_ratio == null && x.goal_hours == null) return '';
    const done = (x.goal_ratio != null && t.ratio >= x.goal_ratio) || (x.goal_hours != null && t.seeding_time >= x.goal_hours * 3600);
    const want = [x.goal_ratio != null && 'ratio ' + x.goal_ratio.toLocaleString('en-GB'), x.goal_hours != null && x.goal_hours.toLocaleString('en-GB') + ' h'].filter(Boolean).join(' or ');
    return h`<div class="small ${done ? 'yes' : 'sub'}">${done ? 'Goal reached, you can stop' : 'Goal: ' + want}</div>`;
  };
  const drawFolders = async () => {
    let html;
    try {
      cache.delete('folders');
      html = h`${(await api('folders')).map((f) => h`<div class="rel"><div class="grow"><div class="strong">${f.kind === 'movie' ? 'Movies' : 'Series'} <code>${f.path}</code></div><div class="small ${f.problem ? 'no' : 'sub'}">${f.problem || join('Free space ' + (f.free / 1024 ** 4 >= 1 ? (f.free / 1024 ** 4).toLocaleString('en-GB', { maximumFractionDigits: 1 }) + ' TiB' : Math.round(f.free / 1024 ** 3) + ' GiB'), 'not mapped: ' + f.unmapped)}</div></div>${!f.problem && h`<button class="pill ${f.unmapped ? 'blue' : 'soft'}" data-scan="${f.kind}">${f.unmapped ? 'Import' : 'Check'}</button>`}${!f.main && h`<button class="pill soft" data-droproot="${f.path}" data-kind="${f.kind}" aria-label="Remove folder ${f.path}">✕</button>`}</div>`)}`;
    } catch (e) { html = h`<p class="no">${e.message}</p>`; }
    if ($('folders')) $('folders').innerHTML = html;
  };

  // The synchronisation of Plex and Trakt runs on the server, the page asks for the result.
  const syncReport = (r, title) => h`<h3>${title}</h3>${r.problem ? h`<p class="no">${r.problem}</p>` : h`<p class="small sub">${join(when(r.at), 'movies: ' + r.movies, 'episodes: ' + r.episodes, 'watched: ' + r.seen)}</p>${!r.lines.length && h`<p>Nothing needs to change.</p>`}`}${r.lines.map((l, i) => h`<details class="other" data-keep="sync${i}"><summary><span>${l.label}</span><span class="sub small">${l.count}</span></summary><p class="small">${l.titles.join(', ')}${l.count > l.titles.length && ` and more: ${l.count - l.titles.length}`}</p></details>`)}${r.notes.map((n) => h`<p class="small sub">${n}</p>`)}`;
  let syncTimer;
  const drawSync = async () => {
    clearTimeout(syncTimer);
    let html;
    try {
      cache.delete('sync'); cache.delete('settings');
      const [s, v] = await Promise.all([api('sync'), api('settings')]), ready = s.trakt && !s.lost && s.plex, skip = v.sync_skip;
      // Without both accounts there is nothing to bring into line, the switches are grey.
      const why = ready ? !s.watchlist && 'The Watchlist can be turned on after you sign in with Plex.' : !s.plex && !s.trakt ? 'This can be turned on after Plex and Trakt are connected.' : !s.plex ? 'This can be turned on after Plex is connected.' : 'This can be turned on after Trakt is connected.';
      if ($('syncwhy')) $('syncwhy').textContent = why || '';
      for (const x of main.querySelectorAll('[data-set^=sync_]')) { const on = ready && (x.dataset.set !== 'sync_watchlist' || s.watchlist); x.disabled = !on; x.checked = !!on && v[x.dataset.set]; }
      if ($('synccode') && !s.trakt) return;
      html = h`<div class="rel"><div class="grow"><div class="strong">Trakt</div><div class="small ${s.lost ? 'no' : 'sub'}">${s.lost ? 'Access has ended, sign in again' : s.trakt ? 'Account ' + s.trakt : v.trakt_id ? 'Not connected' : 'First enter the Client ID below'}</div></div>${s.trakt && !s.lost ? h`<button class="pill soft" data-sync="off">Disconnect</button>` : v.trakt_id && h`<button class="pill blue" data-sync="login">Connect</button>`}</div>
      <div class="rel"><div class="grow"><div class="strong">Plex</div><div class="small sub">${!s.plex ? 'First sign in under Plex above' : s.watchlist ? 'Connected, including the Watchlist' : 'The Watchlist needs you to sign in once more'}</div></div>${s.plex && !s.watchlist && h`<button class="pill blue" data-plex="on">Sign in with Plex</button>`}</div>${s.plex && h`<div id="plexmsg" aria-live="polite"></div>`}
      ${s.libraries.length > 0 && h`<fieldset><legend>Libraries</legend>${s.libraries.map((l) => h`<label class="check"><input type="checkbox" data-library="${l}"${!skip.includes(l) && new Html(' checked')}>${l}</label> `)}</fieldset>`}
      ${ready && h`<div class="acts tools"><button class="pill soft" data-sync="preview"${s.running && new Html(' disabled')}>Trial run</button><button class="pill soft" data-sync="now"${s.running && new Html(' disabled')}>Sync now</button></div>`}<div aria-live="polite">${s.running ? h`<p class="sub">Working, this can take a few minutes…</p>` : h`${s.preview && (!s.last || s.preview.at > s.last.at) && syncReport(s.preview, 'Trial run, nothing was changed')}${s.last && syncReport(s.last, 'Last sync')}`}</div>`;
      if (s.running) syncTimer = setTimeout(() => { if ($('sync')) drawSync(); }, 2000);
    } catch (e) { html = h`<p class="no">${e.message}</p>`; }
    if ($('sync')) $('sync').innerHTML = html;
  };
  const traktStep = (seconds) => setTimeout(() => {
    if (!$('synccode')) return;
    send('POST', 'sync/check').then((r) => { if (r.state === 'done') { $('synccode').remove(); drawSync(); toast('Trakt is connected'); } else traktStep(seconds); }, (err) => { if ($('synccode')) $('synccode').innerHTML = h`<p class="no">${err.message}</p><button class="pill soft" data-sync="login">Try again</button>`; });
  }, seconds * 1000);
  const syncDo = async (what, b) => {
    b.disabled = true;
    try {
      const r = await send('POST', 'sync/' + what);
      if (what === 'login') {
        $('sync').innerHTML = h`<div id="synccode"><p>Enter this code on the Trakt website:</p><p class="code">${r.code}</p><p><a class="link" href="${r.url}" target="_blank" rel="noopener noreferrer">Open Trakt</a></p><p class="small sub">This page will notice when you allow access.</p></div>`;
        traktStep(r.interval);
      } else if (what === 'off') show(true);
      else drawSync();
    } catch (err) { b.disabled = false; toast(err.message); }
  };

  // Choosing another library folder. Only what is attached to the container is visible.
  const openBrowse = async (path) => {
    const me = ++opened;
    $('wintitle').textContent = 'Pick another folder'; $('winsub').textContent = path;
    if (!$('win').open) { $('winbody').innerHTML = ''; $('win').showModal(); }
    let html;
    try {
      const dirs = await api('browse?path=' + encodeURIComponent(path)), base = path === '/' ? '/' : path + '/';
      html = h`${path === '/' ? h`<p class="sub">Ransackarr sees only folders mapped to its container. If yours is missing, add it in Unraid: Ransackarr, Edit, Add another Path.</p>` : h`<p class="sub">Titles stay where they are. New ones keep going to the main folder.</p><div class="acts tools"><button class="pill blue" data-addroot="${path}" data-kind="movie">Use for movies</button><button class="pill blue" data-addroot="${path}" data-kind="series">Use for series</button></div><p class="small" id="rootmsg" role="status"></p><div class="rel"><div class="grow">Up one level</div><button class="pill soft" data-browse="${path.replace(/\/[^/]+$/, '') || '/'}">Back</button></div>`}${dirs.map((d) => h`<div class="rel"><div class="grow strong">${d}</div><button class="pill soft" data-browse="${base + d}" aria-label="Open ${d}">Open</button></div>`)}${!dirs.length && h`<p class="sub">No subfolders.</p>`}`;
    } catch (e) { html = h`<p class="no">${e.message}</p><button class="pill soft" data-browse="/">To the top</button>`; }
    if (me === opened) $('winbody').innerHTML = html;
  };

  // The list of changes. After an update it shows by itself, the first time the page is opened in this browser.
  const versionOver = (a, b) => { const x = a.split('.').map(Number), y = b.split('.').map(Number); for (let i = 0; i < 3; i++) if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) > (y[i] || 0); return false; };
  const openNews = async (since) => {
    const text = await fetch('/api/changelog').then((r) => r.ok ? r.text() : '');
    const all = text.split(/^## /m).slice(1).map((x) => { const [head, ...lines] = x.trim().split('\n'); const [, version, date] = /^(\S+)(?: \((.+)\))?/.exec(head); return { version, date, lines }; });
    const fresh = since ? all.filter((x) => versionOver(x.version, since)) : all;
    if (!fresh.length || (since && $('win').open)) return;
    opened++;
    $('wintitle').textContent = since ? 'Ransackarr has been updated' : 'What is new';
    $('winsub').textContent = since ? 'What is new since version ' + since : 'All versions';
    $('winbody').innerHTML = h`${fresh.map((x) => h`<h3>Version ${x.version}${x.date && h` <span class="sub small">${day(x.date)}</span>`}</h3><ul class="news">${x.lines.filter((l) => l.startsWith('- ')).map((l) => h`<li>${l.slice(2)}</li>`)}</ul>`)}`;
    if (!$('win').open) $('win').showModal();
  };
  const newsOnce = () => api('status').then((s) => {
    const seen = store.get('version');
    store.set('version', s.version);
    if (seen && seen !== s.version) return openNews(seen);
  }).catch(() => {});

  // Adding and editing a tracker.
  const LANGS = { 'cs-CZ': 'Czech', 'sk-SK': 'Slovak', 'en-US': T('English'), 'en-GB': T('English'), 'en-AU': T('English'), 'pl-PL': 'Polish', 'hu-HU': 'Hungarian', 'de-DE': 'German', 'ru-RU': 'Russian', 'fr-FR': 'French', 'es-ES': 'Spanish', 'it-IT': 'Italian' };
  const PRIVACY = { public: T('public'), 'semi-private': T('semi-private'), private: T('private') };
  const isHome = (t) => voices.includes((t.language || '').slice(0, 2));
  const openTrackers = async () => {
    const me = ++opened;
    $('wintitle').textContent = 'Add tracker'; $('winsub').textContent = '';
    $('winbody').innerHTML = h`<p class="sub" role="status">Loading the tracker list…</p>`;
    if (!$('win').open) $('win').showModal();
    try {
      const all = (await api('catalog')).filter((t) => t.movies || t.series);
      if (me !== opened) return;
      $('winsub').textContent = `To choose from: ${all.length}`;
      $('winbody').innerHTML = h`<div class="pick"><input id="trackq" type="search" placeholder="Tracker name" aria-label="Tracker name" autocomplete="off"><select id="trackt" aria-label="Type"><option value="">All</option><option value="home"${voices[0] !== 'en' && new Html(' selected')}>In my audio languages</option><option value="public">Public</option><option value="semi-private">Semi-private</option><option value="private">Private</option></select></div><div class="rel"><div class="grow"><div class="strong">Custom address (Torznab)</div><div class="small sub">Jackett or another ready source</div></div><button class="pill soft" data-picktracker="torznab" data-name="Torznab">Select</button></div><div id="trackl" aria-live="polite"></div>`;
      drawTrackers();
      $('trackq').focus();
    } catch (e) { if (me === opened) $('winbody').innerHTML = h`<p class="no">${e.message}</p><button class="pill soft" data-newtracker>Try again</button>`; }
  };
  const drawTrackers = async () => {
    const all = (await api('catalog')).filter((t) => t.movies || t.series);
    if (!$('trackl')) return;
    const text = plain($('trackq').value.trim()), kind = $('trackt').value;
    // Typing searches among all of them, not only the local ones.
    const hits = all.filter((t) => (!text || plain(t.name + ' ' + t.description).includes(text)) && (!kind || (kind === 'home' ? text || isHome(t) : t.privacy === kind)));
    hits.sort((a, b) => isHome(b) - isHome(a) || plain(b.name).startsWith(text) - plain(a.name).startsWith(text));
    $('trackl').innerHTML = h`${hits.slice(0, 60).map((t) => h`<div class="rel"><div class="grow"><div class="strong">${t.name}</div><div class="small sub">${join(LANGS[t.language] || t.language, PRIVACY[t.privacy] || t.privacy, t.movies && 'movies', t.series && 'TV series')}</div></div><button class="pill soft" data-picktracker="${t.id}" data-name="${t.name}">Select</button></div>`)}${hits.length > 60 && h`<p class="sub">Another ${hits.length - 60}, narrow the name down.</p>`}${!hits.length && h`<p class="sub">There is no such tracker on the list.</p>`}`;
  };
  const trackerOptions = (f) => {
    const o = f.options, chosen = o.categories;
    const check = (k, text) => h`<label class="check"><input type="checkbox" data-opt="${k}"${o[k] && new Html(' checked')}>${text}</label>`;
    const num = (k, text, hint, more = '') => h`<label class="field">${text}<input type="number" min="0" step="any" data-opt="${k}" value="${o[k]}" placeholder="${hint}"${new Html(more)}></label>`;
    return h`<details class="other wide"><summary><span>Advanced settings</span></summary><div class="fields">
      <fieldset class="wide"><legend>When to use the tracker</legend>${check('rss', 'Latest releases (RSS)')}${check('auto', 'Search for missing titles automatically')}${check('manual', 'Manual search')}</fieldset>
      ${num('priority', 'Priority, 1 is the highest', '25', ' max="50"')}${num('min_seeders', 'Minimum seeders', 'from settings')}${num('searches_per_day', 'Searches per 24 hours', 'no limit')}${num('grabs_per_day', 'Downloads per 24 hours', 'no limit')}${num('timeout', 'Wait for an answer (seconds)', '45', ' max="180"')}${num('seed_ratio', 'Seed to ratio', 'no goal')}${num('seed_hours', 'Or seed for hours', 'no goal')}
      <div class="wide">${check('magnet', 'Prefer a magnet over the torrent file')} ${check('proxy', 'Connect through the proxy from settings')}</div>
      ${f.categories.length > 1 && h`<fieldset class="wide"><legend>Categories, none selected means all</legend><div class="cats">${f.categories.map(([id, text]) => h`<label class="check"><input type="checkbox" data-cat="${id}"${chosen.includes(id) && new Html(' checked')}>${text}</label>`)}</div></fieldset>`}</div></details>`;
  };
  const trackerForm = (name, f, id, def) => {
    const torznab = f.links[0].includes('torznab.invalid');
    opened++;
    $('wintitle').textContent = name; $('winsub').textContent = id ? 'Edit tracker' : 'New tracker';
    $('winbody').innerHTML = h`${f.notes.map((n) => h`<p class="sub small">${n}</p>`)}<form class="fields" id="trackform" data-id="${id || ''}" data-def="${def || ''}">
      ${torznab && h`<label class="field">Name<input name="name" value="${id ? name : ''}" placeholder="e.g. Jackett" autocomplete="off" required></label>`}<label class="field">Address<input name="url" type="url"${!torznab && new Html(' list="tracklinks"')} value="${torznab && !id ? '' : f.url || f.links[0]}"${torznab && new Html(' placeholder="http://jackett:9117/api/v2.0/indexers/name/results/torznab/"')} autocomplete="off" required><datalist id="tracklinks">${f.links.map((l) => h`<option value="${l}"></option>`)}</datalist></label>
      ${f.fields.map((x) => x.type === 'checkbox' ? h`<label class="check"><input type="checkbox" name="${x.name}"${x.value && new Html(' checked')}>${x.label}</label>` : x.type === 'select' ? h`<label class="field">${x.label}<select name="${x.name}">${x.options.map(([k, t]) => h`<option value="${k}"${String(x.value) === k && new Html(' selected')}>${t}</option>`)}</select></label>` : h`<label class="field">${{ Username: 'Name', Password: 'Password' }[x.label] || x.label}<input name="${x.name}" type="${x.type === 'password' ? 'password' : 'text'}" value="${x.type === 'password' ? '' : x.value}" placeholder="${x.type === 'password' && x.value ? 'Saved, fill in only to change it' : ''}" autocomplete="${x.type === 'password' ? 'new-password' : 'off'}"></label>`)}
      ${trackerOptions(f)}<div class="acts"><button class="pill blue">${id ? 'Save' : 'Test and save'}</button>${!id && h`<button type="button" class="pill soft" data-newtracker>Back to the list</button>`}</div><p class="small sub" role="status"></p></form>`;
    if (!$('win').open) $('win').showModal();
  };
  // A sign-in that needs an image typed out.
  const askCaptcha = (r, name, problem) => {
    opened++;
    $('wintitle').textContent = name; $('winsub').textContent = 'Type the text from the image';
    $('winbody').innerHTML = h`<form class="fields" id="captcha" data-token="${r.token}" data-name="${name}"><div class="wide"><img class="captcha" src="${r.captcha}" alt="Image with text to type out"></div><label class="field">Text from the image<input name="text" autocomplete="off" required></label><div class="acts"><button class="pill blue">Sign in</button></div><p class="small no" role="status">${problem}</p></form>`;
    if (!$('win').open) $('win').showModal();
    $('winbody').querySelector('input').focus();
  };
  const sendCaptcha = async (form) => {
    const out = form.querySelector('[role=status]'), b = form.querySelector('button');
    b.disabled = true; out.className = 'small sub'; out.textContent = 'Signing in…';
    try {
      const r = await send('POST', 'captcha', { token: +form.dataset.token, text: form.elements.namedItem('text').value });
      if (r.captcha) return askCaptcha(r, form.dataset.name, 'The text did not match, try a new image.');
      $('win').close(); toast(`The tracker works, found ${r.found} releases`); show(true);
    } catch (e) { out.className = 'small no'; out.textContent = e.message + ' Close the window and try again.'; }
  };
  const openStats = async (id, name) => {
    const me = ++opened, KIND = { rss: 'Latest', auto: 'Automatic', manual: 'Manual', grab: 'Grab' };
    $('wintitle').textContent = name; $('winsub').textContent = 'Last 30 days';
    $('winbody').innerHTML = h`<p class="sub" role="status">Loading…</p>`;
    if (!$('win').open) $('win').showModal();
    let html;
    try {
      cache.delete(`trackers/${id}/stats`);
      const { sum: s, list: l } = await api(`trackers/${id}/stats`);
      html = h`<div class="row"><span>Searches</span><div>${s.searches}, in 24 hours ${s.today_searches}</div></div><div class="row"><span>Grabs</span><div>${s.grabs}, in 24 hours ${s.today_grabs}</div></div><div class="row"><span>Errors</span><div>${s.errors}</div></div><div class="row"><span>Response time</span><div>${s.ms == null ? 'not measured yet' : 'on average ' + (s.ms / 1000).toLocaleString('en-GB', { maximumFractionDigits: 1 }) + ' s'}</div></div>
        <h3>Recent</h3>${l.length ? l.map((x) => h`<div class="rel"><div class="grow"><div class="strong">${x.text || 'Latest releases'}</div><div class="small sub">${join(KIND[x.kind], new Date(x.at * 1000).toLocaleString('en-GB', { dateStyle: 'medium', timeStyle: 'short' }), x.kind !== 'grab' && !x.error && 'found: ' + x.found)}</div>${x.error && h`<div class="small no">${x.error}</div>`}</div></div>`) : h`<p class="sub">The tracker has not been used yet.</p>`}`;
    } catch (e) { html = h`<p class="no">${e.message}</p>`; }
    if (me === opened) $('winbody').innerHTML = html;
  };
  const saveTracker = async (form) => {
    const out = form.querySelector('[role=status]'), b = form.querySelector('.blue'), body = { settings: {}, options: { categories: [] } }, me = opened;
    for (const i of form.querySelectorAll('input, select')) {
      if (i.dataset.cat) { if (i.checked) body.options.categories.push(i.dataset.cat); }
      else if (i.dataset.opt) { if (i.type === 'checkbox') body.options[i.dataset.opt] = i.checked; else if (i.value !== '') body.options[i.dataset.opt] = Number(i.value); }
      else if (i.name === 'url' || i.name === 'name') body[i.name] = i.value.trim();
      else if (i.type === 'checkbox') body.settings[i.name] = i.checked;
      else if (i.type !== 'password' || i.value) body.settings[i.name] = i.value;
    }
    if (!form.dataset.id) body.definition = form.dataset.def;
    b.disabled = true; out.className = 'small sub'; out.textContent = 'Saving…';
    try {
      const r = await send(form.dataset.id ? 'PUT' : 'POST', 'trackers' + (form.dataset.id ? '/' + form.dataset.id : ''), body);
      if (r.captcha) return askCaptcha(r, form.elements.namedItem('name')?.value || $('wintitle').textContent);
      if (me === opened) $('win').close();
      toast(r.found == null ? 'Saved' : `The tracker works, found ${r.found} releases`);
      show(true);
    } catch (e) { b.disabled = false; out.className = 'small no'; out.textContent = e.message; }
  };

  // New titles are searched for only after a short pause in typing.
  const more = { text: '', html: null, timer: 0 };
  const searchMore = () => {
    clearTimeout(more.timer);
    const text = q.value.trim();
    if (text.length < 2 || text === more.text) return;
    more.timer = setTimeout(async () => {
      let html;
      try {
        const found = await api('search?q=' + encodeURIComponent(text));
        html = h`<h2>Add new</h2>${found.length ? h`<div class="grid">${found.map(hitCard)}</div>` : h`<p class="sub">No more titles found.</p>`}`;
      } catch (e) { html = h`<h2>Add new</h2><p>${e.message}</p>`; }
      if (q.value.trim() !== text) return;
      Object.assign(more, { text, html });
      if ($('more')) $('more').innerHTML = html;
    }, 350);
  };

  let turn = 0, drawn = '';
  // Live refreshing. An open window, a field being typed in or a waiting confirmation is not overwritten.
  const LIVE = ['overview', 'movies', 'series', 'movie', 'show', 'collections', 'collection', 'calendar', 'downloads', 'events'];
  let clicked = 0;
  const still = () => picked || $('win').open || (Date.now() - clicked < 15000 && main.querySelector('[data-sure]')) || main.querySelector('button:disabled:not([data-done])') || (main.contains(document.activeElement) && document.activeElement.matches('input, select, textarea'));
  let beat = null, busy = false;
  const pulse = async () => {
    const page = /^#?([a-z]+)/.exec(location.hash || '#overview')?.[1];
    if (document.hidden || busy || locked) return;
    busy = true;
    try {
      const p = await fetch('/api/pulse').then((r) => { if (r.status === 401) lock(); return r.ok ? r.json() : Promise.reject(); });
      Object.assign(active, { n: p.downloads, bad: p.problems, failing: p.failing }); drawActive();
      if (!LIVE.includes(page)) { if (beat !== null && beat !== p.at) cache.clear(); beat = p.at; return; }
      const moving = page === 'downloads' || page === 'events' || main.querySelector('.dot.queue');
      const changed = beat !== null && beat !== p.at;
      if ((changed || (moving && ['downloads', 'events', 'movie', 'show'].includes(page))) && !still()) { if (changed) cache.clear(); beat = p.at; await show('live'); }
      else if (beat === null) beat = p.at;
    } catch { /* the server is restarting, it is tried again */ } finally { busy = false; }
  };
  setInterval(pulse, 3000); setInterval(() => { if (!document.hidden) loadPlaying(); }, 20000);
  setInterval(() => { if (!document.hidden) tickPlaying(); }, 1000); setTimeout(pulse, 300);
  // Every step of the history has a number. On return it restores the position on the page.
  const PARENT = { cleanup: 'settings', movie: 'movies', collection: 'collections', show: 'series', addmovie: 'search', addshow: 'search' };
  const spots = new Map();
  let step = history.state?.step || 0;
  history.scrollRestoration = 'manual';
  history.replaceState({ step }, '');
  const walk = () => {
    spots.set(step, scrollY);
    // It applies to every step separately, only some browsers carry it over to a new one.
    history.scrollRestoration = 'manual';
    const known = history.state?.step;
    if (known === undefined) { step += 1; spots.delete(step); history.replaceState({ step }, ''); } else step = known;
  };
  const show = async (keep) => {
    const mine = ++turn;
    const [, name, id] = /^#?([a-z]+)(?:-(\d+|[a-z]+))?$/.exec(location.hash || '#overview') || [];
    const view = VIEWS[name] ? name : 'overview';
    const inner = view === 'settings' && PARTS[id];
    $('back').hidden = !PARENT[view] && !inner;
    drawNav(PARENT[view] || view, (await api('overview').catch(() => ({}))).counts);
    let html;
    try { html = await VIEWS[view](id); } catch (e) { html = h`<div class="pad page"><h1>Could not load</h1><p>${e.message}</p><p><a class="pill blue" href="#overview">Back to overview</a></p></div>`; }
    if (mine !== turn) return;
    // On a refresh, expanded parts stay open and an unchanged page is not redrawn.
    const text = String(html), shut = keep && [...main.querySelectorAll('details[data-keep]')].map((x) => [x.dataset.keep, x.open]);
    if (keep === 'live' && text === drawn) return;
    drawn = text;
    main.innerHTML = text;
    drawReel();
    if (picked) drawPicked(); else $('bulk').hidden = true;
    if (shut) for (const [k, on] of shut) { const x = main.querySelector(`details[data-keep="${k}"]`); if (x) x.open = on; }
    if (view === 'search') searchMore();
    if (view === 'overview') loadPlaying();
    main.querySelectorAll('form[data-pick]').forEach(pickFields);
    if (id === 'library') drawFolders();
    if (id === 'players') drawSync();
    if (id === 'access') drawAccount();
    if (!keep) { scrollTo(0, spots.get(step) || 0); main.focus({ preventScroll: true }); }
  };

  const tint = () => { $('tint').content = getComputedStyle(document.body).backgroundColor; };
  const look = (v) => { if (v === 'auto') delete document.documentElement.dataset.look; else document.documentElement.dataset.look = v; tint(); };
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', tint);
  look(store.get('look') || 'auto');

  const press = (b) => b.parentNode.querySelectorAll('button').forEach((x) => x.setAttribute('aria-pressed', x === b));
  // Signing in with a Plex account. The server watches the result, it does not depend on the Plex window.
  const jellyIn = async (f) => {
    const out = f.querySelector('[role=status]'), x = f.elements, url = x.jellyfin_url.value.trim(), done = () => { toast('Jellyfin is connected'); show(true); };
    out.textContent = 'Testing…';
    try {
      if (x.way.value === 'key') { await send('PUT', 'settings', { jellyfin_url: url, jellyfin_key: x.jellyfin_key.value.trim() }); await send('POST', 'test/jellyfin'); return done(); }
      if (x.way.value === 'login') { await send('POST', 'jellyfin/login', { url, name: x.name.value.trim(), password: x.password.value }); return done(); }
      out.textContent = `Code: ${(await send('POST', 'jellyfin/code', { url })).code}. Confirm it in Jellyfin, this page will notice by itself.`;
      while (f.isConnected) {
        await new Promise((ok) => setTimeout(ok, 2000));
        if ((await send('POST', 'jellyfin/check', {})).done) return done();
      }
    } catch (err) { out.textContent = err.message; }
  };
  const plexSay = (html) => { if ($('plexmsg')) $('plexmsg').innerHTML = html; };
  const plexFail = (err) => { plexSay(h`<p class="no">${err.message}</p>`); const b = document.querySelector('[data-plex=on]'); if (b) b.disabled = false; };
  const plexStep = (promise) => promise.then((r) => {
    if (!$('plexmsg')) return;
    if (r.state === 'done') show(true);
    else if (r.state === 'choose') plexSay(h`<p class="sub">Pick a server:</p><div class="acts tools">${r.servers.map((x) => h`<button class="pill soft" data-server="${x.id}">${x.name}</button>`)}</div>`);
    else setTimeout(() => { if ($('plexmsg')) plexStep(send('POST', 'plex/check')); }, 2000);
  }, plexFail);
  const plexLogin = async (b) => {
    b.disabled = true;
    // The window has to be opened right at the click, the browser blocks it otherwise.
    const win = open('', '_blank');
    if (win) win.opener = null;
    plexSay(h`<p class="sub">Opening Plex…</p>`);
    try {
      const { url } = await send('POST', 'plex/login');
      if (win) win.location.replace(url);
      plexSay(h`<p class="sub">Sign in in the Plex window, then come back here. ${win ? 'Did the window not open?' : 'The browser blocked the window.'} <a class="link" href="${url}" target="_blank" rel="noopener noreferrer">Open sign-in</a></p>`);
      plexStep(send('POST', 'plex/check'));
    } catch (err) { win?.close(); plexFail(err); }
  };
  $('back').addEventListener('click', () => { if (step > 0) history.back(); else location.hash = location.hash.startsWith('#settings-') ? 'settings' : PARENT[/^#([a-z]+)/.exec(location.hash)?.[1]] || 'overview'; });
  // Values of a chart column at the pointer, a tap on a phone does the same.
  const tip = document.createElement('div'); tip.id = 'tip'; tip.hidden = true; document.body.append(tip);
  document.addEventListener('pointerover', (e) => {
    const c = e.target.closest?.('[data-tip]');
    tip.hidden = !c;
    if (!c) return;
    const line = (n, name) => { const p = document.createElement('div'), b = document.createElement('b'); b.textContent = n; p.append(b, ' ' + name); return p; }, title = document.createElement('div');
    title.textContent = c.dataset.tip; title.className = 'sub';
    tip.replaceChildren(title, line(c.dataset.a, c.dataset.first), ...(c.dataset.second ? [line(c.dataset.b, c.dataset.second)] : []));
    const r = c.getBoundingClientRect(), w = tip.offsetWidth;
    tip.style.left = Math.max(8, Math.min(innerWidth - w - 8, r.left + r.width / 2 - w / 2)) + 'px'; tip.style.top = Math.max(8, r.top - tip.offsetHeight - 6) + 'px';
  });
  addEventListener('scroll', () => { tip.hidden = true; }, { passive: true });
  addEventListener('hashchange', () => { tip.hidden = true; });
  $('nav').addEventListener('click', (e) => {
    if (e.target.closest('[data-more]')) openMore();
    // Tapping the open page takes it back to the top.
    else if (e.target.closest('a')?.hash === (location.hash || '#overview')) scrollTo({ top: 0, behavior: 'smooth' });
  });
  $('win').addEventListener('click', (e) => { if (e.target.closest('a')?.hash === location.hash && location.hash) $('win').close(); });
  q.addEventListener('keydown', (e) => { if (e.key === 'Enter') q.blur(); });
  document.addEventListener('click', (e) => {
    const b = e.target.closest('button');
    clicked = Date.now();
    // While selecting several titles a click marks, it does not open.
    const tile = picked && e.target.closest('main a[href^="#movie-"], main a[href^="#show-"]');
    if (tile) { e.preventDefault(); const id = +tile.hash.split('-')[1]; if (!picked.delete(id)) picked.add(id); return drawPicked(); }
    if (b?.dataset.slide) slideTo(+b.dataset.slide);
    if (b && 'reelstop' in b.dataset) { reel.stop = !reel.stop; drawReel(); document.querySelector('[data-reelstop]').focus(); }
    if (b?.dataset.filter) { filter[location.hash] = b.dataset.filter; show(); }
    if (b?.dataset.adder) openAdd(b.dataset.adder, b.dataset.text);
    if (b?.dataset.pick) pickNew(b.dataset.kind, b.dataset.pick, b.dataset.text);
    if (b?.dataset.find) openVersions(JSON.parse(b.dataset.find));
    if ('close' in (b?.dataset || {}) || e.target === $('win')) $('win').close();
    const act = (promise, done) => { b.disabled = true; promise.then((r) => { b.textContent = done(r); b.dataset.done = 1; }, (err) => { b.disabled = false; b.textContent = err.message; }); };
    if (b?.dataset.grab) {
      const name = $('wintitle').nextElementSibling.textContent, me = opened;
      act(send('POST', 'grab/' + b.dataset.grab, { seed: $('seed').checked }).then(() => {
        // The window closes only if it does not belong to another title in the meantime.
        if (me === opened && $('win').open) $('win').close();
        toast(name ? `Downloading: ${name}` : 'Downloading');
        show(true);
      }), () => 'Downloading');
    }
    if (b?.dataset.scan) openScan(b.dataset.scan);
    if (b?.dataset.adopt) adoptRow(b.closest('.found'), b);
    if ('adoptall' in (b?.dataset || {})) adoptAll(b);
    if (b?.dataset.lookup) lookup(b.closest('.found'));
    if ('refresh' in (b?.dataset || {})) {
      b.disabled = true;
      $('newsmsg').textContent = 'Working, it may take a minute…';
      send('POST', 'run/refresh').then((r) => 'Done. ' + (r.news.join('. ') || 'Nothing new.'), (err) => err.message).then((t) => { b.disabled = false; if ($('newsmsg')) $('newsmsg').textContent = t; });
    }
    const twice = (question, method, path, body, text) => {
      // A second click confirms.
      if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = question; return; }
      b.disabled = true;
      send(method, path, body).then(() => { toast(text); show(true); }, (err) => { b.disabled = false; toast(err.message); });
    };
    const on = (k) => k in (b?.dataset || {});
    if (on('news')) openNews();
    if (on('names')) openNames(b.dataset.names, b.dataset.title);
    if (on('files')) openFiles(b.dataset.files, b.dataset.title);
    if (on('assign')) openAssign(b.dataset.assign, b.dataset.movie);
    if (on('claim')) openClaim(b.dataset.claim, b.dataset.name);
    if (on('claimto')) { const [kind, id] = b.dataset.claimto.split('/'); b.disabled = true; send('POST', `queue/${$('claimq').dataset.hash}/claim`, { kind, id: +id }).then(() => { $('win').close(); toast('Assigned, it will be saved after the download'); show(true); }, (err) => { b.disabled = false; toast(err.message); }); }
    const again = () => { show(true); openFiles(b.dataset.put || b.dataset.bin, $('winsub').textContent); };
    if (on('put')) { b.disabled = true; send('PUT', `library/${b.dataset.put}/files`, { file: b.dataset.file, main: !!b.dataset.main }).then(() => { toast('Saved'); again(); }, (err) => { b.disabled = false; toast(err.message); }); }
    if (on('bin')) { if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Really trash it?'; } else { b.disabled = true; send('DELETE', `library/${b.dataset.bin}/files`, { file: b.dataset.file }).then(() => { toast('The file is in the trash and is no longer monitored'); again(); }, (err) => { b.disabled = false; toast(err.message); }); } }
    if (on('pickstart')) { picked = new Set(); drawPicked(); }
    if (on('pickend')) { picked = null; drawPicked(); for (const a of main.querySelectorAll('a.on')) a.classList.remove('on'); }
    if (on('pickall')) { for (const a of main.querySelectorAll('a[href^="#movie-"], a[href^="#show-"]')) picked.add(+a.hash.split('-')[1]); drawPicked(); }
    if (on('bulk')) openBulk(b.dataset.bulk);
    if (on('delete')) openDelete(b.dataset.delete, b.dataset.title, b.dataset.part, b.dataset.episode);
    if (on('period')) { filter['#stats'] = b.dataset.period; show(true); }
    if (on('events')) { filter['#events'] = b.dataset.events; show(true); }
    const work = (text, promise, done) => { const was = b.textContent; b.disabled = true; b.textContent = text; promise.then((r) => { toast(done(r)); }, (err) => { toast(err.message); }).then(() => { b.disabled = false; b.textContent = was; cache.clear(); show(true); }); };
    if (on('fresh')) work('Refreshing…', send('POST', `library/${b.dataset.fresh}/refresh`), (r) => r.news.join('. ') || 'Refreshed, nothing new');
    if (on('seek')) work('Searching…', send('POST', `library/${b.dataset.seek}/search`), (r) => r.picked ? (r.picked === 1 ? 'Downloading' : `Releases downloading: ${r.picked}`) : 'No suitable version found, try Interactive search');
    if (on('nowait')) work('Searching…', send('POST', 'waiting/' + b.dataset.nowait), (r) => r.picked ? 'Downloading' : 'No suitable version found right now');
    if (on('stopwait')) work('Cancelling…', send('DELETE', 'waiting/' + b.dataset.stopwait), () => 'Waiting cancelled');
    if (on('profile')) openProfile(b.dataset.profile);
    if (on('health')) { b.disabled = true; loadHealth().then(() => { b.disabled = false; }); }
    if (on('ical')) api('calendar').then(({ key }) => openWin('Calendar on your phone', 'Monitored movies and episodes, a month back and a year ahead.', h`<p>On an iPhone open this page and tap Subscribe. Elsewhere add the address to your calendar as a URL subscription. The phone refreshes it on your home Wi-Fi or VPN.</p><div class="acts tools"><a class="pill blue" href="webcal://${location.host}/calendar.ics?key=${key}">Subscribe to everything</a><a class="pill soft" href="webcal://${location.host}/calendar.ics?kind=series&key=${key}">Series only</a><a class="pill soft" href="webcal://${location.host}/calendar.ics?kind=movie&key=${key}">Movies only</a></div>${address('Address', location.origin + '/calendar.ics?key=' + key)}<p class="small sub">The address contains your key, do not send it to anyone. You get a new one after changing the password.</p>`), (err) => toast(err.message));
    if (on('backup')) { b.disabled = true; send('POST', 'backups').then(() => 'Backup done', (err) => err.message).then((t) => { toast(t); show(true); }); }
    if (on('checkbackup')) work('Verifying…', send('POST', `backups/${b.dataset.checkbackup}/check`), () => 'The backup is fine and can be restored');
    if (on('restorebackup')) {
      if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Really restore?'; toast('The library, history and settings go back to the state in the backup. The current state is backed up first.'); }
      else { b.disabled = true; send('POST', 'backups/' + b.dataset.restorebackup).then(() => { toast('The database is restored'); return Promise.all([loadProfiles(), loadRoots()]).then(mode); }, (err) => toast(err.message)).then(() => show(true)); }
    }
    if (on('dropbackup')) { if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Really delete?'; } else { b.disabled = true; send('DELETE', 'backups/' + b.dataset.dropbackup).then(() => toast('Backup deleted'), (err) => toast(err.message)).then(() => show(true)); } }
    if (on('dropprofile')) { if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Really remove?'; } else api('profiles').then((d) => putProfiles(d.profiles.filter((p) => p.id !== b.dataset.dropprofile))).then(() => { toast('Profile removed'); show(true); }, (err) => { toast(err.message); show(true); }); }
    if (on('move')) { const row = b.closest('.tier'), to = b.dataset.move === '1' ? row.nextElementSibling : row.previousElementSibling; if (to) { if (b.dataset.move === '1') to.after(row); else to.before(row); b.focus(); } }
    if (on('addrule')) $('rulelist').insertAdjacentHTML('beforeend', ruleRow({ what: 'word', value: '', points: 50 }).s);
    if (on('droprule')) b.closest('.rule').remove();
    if (on('list')) openList(b.dataset.list);
    if (on('droplist')) twice('Really remove?', 'DELETE', 'lists/' + b.dataset.droplist, undefined, 'List removed, the added titles stayed');
    if (on('runlist')) work('Working…', send('POST', 'lists/' + b.dataset.runlist), (r) => r.added ? `Titles added: ${r.added}` : 'Nothing new on the list');
    if (on('allow')) work('Allowing…', send('DELETE', 'excluded/' + b.dataset.allow), () => 'Allowed');
    if (on('fill')) openFill(b.dataset.fill);
    if (on('collections')) { filter['#collections'] = b.dataset.collections; show(true); }
    if (on('sync')) syncDo(b.dataset.sync, b);
    if (on('mute')) act(send('PUT', 'settings', { discord: { discord_webhook: '' }, telegram: { telegram_token: '', telegram_chat: '' }, ntfy: { ntfy_url: '', ntfy_token: '' }, mail: { mail_host: '', mail_password: '' } }[b.dataset.mute]).then(() => show(true)), () => 'Turned off');
    if (on('noproxy')) act(send('PUT', 'settings', { proxy_url: '' }).then(() => show(true)), () => 'Cancelled');
    if (on('browse')) openBrowse(b.dataset.browse);
    if (on('addroot')) {
      const { kind, addroot: path } = b.dataset;
      b.disabled = true;
      send('POST', 'folders', { kind, path }).then(() => { toast('Folder added'); loadRoots(); show(true); openScan(kind); }, (err) => { b.disabled = false; $('rootmsg').className = 'small no'; $('rootmsg').textContent = err.message; });
    }
    if (on('droproot')) twice('Really remove?', 'DELETE', 'folders', { kind: b.dataset.kind, path: b.dataset.droproot }, 'The folder is removed, the files stayed on the disk');
    if (on('stats')) openStats(b.dataset.stats, b.dataset.name);
    if (on('newtracker')) openTrackers();
    if (on('picktracker')) { b.disabled = true; api('catalog/' + b.dataset.picktracker).then((f) => trackerForm(b.dataset.name, f, null, b.dataset.picktracker), (err) => { b.disabled = false; toast(err.message); }); }
    if (on('edittracker')) api('trackers').then((l) => { const f = l.find((x) => x.id === +b.dataset.edittracker); if (f) trackerForm(f.name, f, f.id); });
    if (on('droptracker')) twice('Really remove?', 'DELETE', 'trackers/' + b.dataset.droptracker, undefined, 'Tracker removed');
    if (on('trytracker')) {
      const out = b.closest('.rel').querySelector('[role=status]');
      b.disabled = true; out.className = 'small sub'; out.textContent = 'Testing…';
      send('POST', 'trackers/' + b.dataset.trytracker).then((r) => { if (r.captcha) { out.textContent = 'An image needs to be typed out'; return askCaptcha(r, b.dataset.name); } out.className = 'small yes'; out.textContent = `It works, found ${r.found} releases`; }, (err) => { out.className = 'small no'; out.textContent = err.message; }).then(() => { b.disabled = false; });
    }
    if (b?.dataset.dropver) twice('Really trash it?', 'DELETE', `movies/${b.dataset.dropver}/version`, { file: b.dataset.file }, 'The version is in the trash');
    if ('erase' in (b?.dataset || {})) twice(b.dataset.erase ? 'Really delete?' : 'Really delete everything?', 'DELETE', 'trash' + (b.dataset.erase && '/' + b.dataset.erase), undefined, 'Deleted');
    if (b?.dataset.keeptitle || b?.dataset.unkeep) { b.disabled = true; send(b.dataset.unkeep ? 'DELETE' : 'PUT', 'cleanup/' + (b.dataset.unkeep || b.dataset.keeptitle)).then(() => show(true), (err) => { b.disabled = false; toast(err.message); }); }
    if (b?.dataset.restore) { b.disabled = true; send('POST', 'trash/' + b.dataset.restore).then(() => { toast('Restored'); show(true); }, (err) => { b.disabled = false; toast(err.message); }); }
    if (b?.dataset.other) {
      // A second click confirms.
      if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Cancel this one and look for another?'; }
      else { b.disabled = true; b.textContent = 'Searching…'; send('POST', 'queue/' + b.dataset.other).then((r) => { toast(r.next ? 'Downloading: ' + r.next : 'This version is blocked, no other suitable one was found'); show(true); }, (err) => { b.disabled = false; b.textContent = err.message; }); }
    }
    if (b?.dataset.block) act(send('POST', 'block/' + b.dataset.block), () => 'Release blocked');
    if (b?.dataset.retry) act(send('PUT', 'queue/' + b.dataset.retry), () => 'It will retry within a minute');
    if (b?.dataset.stop) {
      // A second click confirms.
      if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Really delete?'; }
      else act(send('DELETE', 'seeding/' + b.dataset.stop), () => 'Deleted');
    }
    if (b?.dataset.forget) act(send('DELETE', 'queue/' + b.dataset.forget), () => 'Removed');
    if (b?.dataset.unblock) act(send('DELETE', 'blocklist', { guid: b.dataset.unblock }), () => 'Allowed');
    if (b?.dataset.watch) {
      const body = { monitored: b.dataset.on !== 'true' };
      if (b.dataset.season) body.season = +b.dataset.season;
      send('PUT', 'library/' + b.dataset.watch, body).then(() => {
        b.dataset.on = body.monitored;
        b.textContent = (body.monitored ? (b.dataset.season ? 'Do not monitor' : 'Stop monitoring') : 'Monitor') + (b.dataset.season ? ' the season' : '');
      }, (err) => { b.textContent = err.message; });
    }
    if (b?.dataset.key === 'in') keyIn();
    if (b?.dataset.key === 'add') keyAdd();
    if (b?.dataset.dropnet) saveNets(nets.filter((n) => n !== b.dataset.dropnet));
    if (b?.dataset.session) send('DELETE', 'account/session/' + b.dataset.session, {}).then(drawAccount, (err) => toast(err.message));
    if (b && 'logout' in b.dataset) send('POST', 'logout', {}).then(() => location.reload(), (err) => toast(err.message));
    if (b?.dataset.dropkey || (b && 'dropaccount' in b.dataset)) {
      if (!b.dataset.sure) { b.dataset.sure = 1; b.textContent = 'Really remove?'; }
      else send('DELETE', b.dataset.dropkey ? 'account/passkey/' + b.dataset.dropkey : 'account', { old: old() }).then(drawAccount, (err) => { toast(err.message); drawAccount(); });
    }
    if (b?.dataset.jelly === 'off') act(send('PUT', 'settings', { jellyfin_url: '', jellyfin_key: '' }).then(() => show(true)), () => 'Disconnected');
    if (b?.dataset.plex === 'on') plexLogin(b);
    if (b?.dataset.plex === 'off') act(send('PUT', 'settings', { plex_url: '', plex_token: '', plex_name: '' }).then(() => show(true)), () => 'Disconnected');
    if (b?.dataset.server) plexStep(send('POST', 'plex/server', { id: b.dataset.server }));
    if (b?.dataset.run) {
      $('runmsg').textContent = 'Working, it may take a minute…';
      b.disabled = true;
      send('POST', 'run/' + b.dataset.run).then((r) => `Done. Releases picked: ${r.picked}.`, (err) => err.message).then((t) => { b.disabled = false; if ($('runmsg')) $('runmsg').textContent = t; });
    }
    if (b?.dataset.test) {
      const out = b.closest('form, .fields').querySelector('[role=status]');
      out.textContent = 'Testing…';
      send('POST', 'test/' + b.dataset.test).then((r) => { out.textContent = r.text; }, (err) => { out.textContent = err.message; });
    }
    if (b?.dataset.lang && b.dataset.lang !== document.documentElement.lang) send('PUT', 'settings', { language: b.dataset.lang }).then(() => location.reload(), (err) => toast(err.message));
    if (b?.dataset.stage) {
      const at = b.dataset.stage;
      store.set('stage', at === 'end' ? '0' : at);
      if (at === 'end') send('PUT', 'settings', { welcomed: true }).then(() => { location.hash = 'overview'; }, (err) => toast(err.message));
      else if (location.hash === '#welcome') show(); else location.hash = 'welcome';
    }
    if (b?.dataset.look) { store.set('look', b.dataset.look); look(b.dataset.look); press(b); }
  });
  // Swiping the hero image with a finger.
  let touch = null;
  main.addEventListener('touchstart', (e) => { touch = e.target.closest('#reel') && e.touches.length === 1 ? e.touches[0] : null; }, { passive: true });
  main.addEventListener('touchend', (e) => {
    const from = touch, to = e.changedTouches[0], n = reel.list.length;
    touch = null;
    if (!from || n < 2) return;
    const x = to.clientX - from.clientX, y = to.clientY - from.clientY;
    if (Math.abs(x) > 50 && Math.abs(x) > 2 * Math.abs(y)) slideTo((reel.at + (x < 0 ? 1 : n - 1)) % n);
  }, { passive: true });
  main.addEventListener('change', (e) => {
    const t = e.target, form = t.closest('[data-change]');
    if (t.dataset.sortby) { store.set('sort-' + t.dataset.sortby, t.value); t.blur(); show(true); }
    if ('filterby' in t.dataset) { filter[location.hash] = t.value; t.blur(); show(true); }
    if (t.dataset.trackeron) send('PUT', 'trackers/' + t.dataset.trackeron, { enabled: t.checked }).then(() => show(true), (err) => { t.checked = !t.checked; toast(err.message); });
    if ('idle' in t.dataset) send('PUT', 'settings', { idle_months: +t.value }).then(() => show(true), (err) => toast(err.message));
    if (t.dataset.library) send('PUT', 'settings', { sync_skip: [...document.querySelectorAll('[data-library]')].filter((x) => !x.checked).map((x) => x.dataset.library) }).catch((err) => { t.checked = !t.checked; toast(err.message); });
    if (t.dataset.access) send('PUT', 'account/access', { [t.dataset.access]: t.checked, old: old() }).then(drawAccount, (err) => { toast(err.message); drawAccount(); });
    if (t.name === 'torrent_client' || t.name === 'qbit_auth') { const f = t.form, c = f.elements.torrent_client.value; f.dataset.pick = c === 'qbittorrent' ? 'qbittorrent-' + f.elements.qbit_auth.value : c; pickFields(f); }
    if (t.name === 'way') { t.form.dataset.pick = t.value; pickFields(t.form); }
    if (t.dataset.set) send('PUT', 'settings', { [t.dataset.set]: t.checked }).then(mode, () => { t.checked = !t.checked; });
    if (form) {
      const out = form.querySelector('[role=status]');
      send('PUT', 'library/' + form.dataset.change, { quality: form.elements.quality.value, dub: form.elements.dub.checked, ...(t.name === 'follow' && t.value && { follow: t.value }) }).then(() => { out.textContent = 'Saved'; if (t.name === 'follow') show(true); }, (err) => { out.textContent = err.message; });
    }
  });
  $('win').addEventListener('change', (e) => { if (e.target.id === 'trackt') drawTrackers(); });
  main.addEventListener('change', (e) => { if (e.target.dataset.r === 'what') e.target.parentNode.querySelector('.slot').innerHTML = ruleValue(e.target.value, ''); });
  $('win').addEventListener('change', (e) => { const row = e.target.closest('.found'); if (row && e.target.tagName === 'SELECT') { row.dataset.sure = 'false'; rowState(row); } });
  $('win').addEventListener('keydown', (e) => { const row = e.target.closest('.found'); if (row && e.key === 'Enter' && e.target.type === 'search') lookup(row); });
  $('win').addEventListener('input', (e) => { if (e.target.id === 'addq') findNew(); if (e.target.id === 'claimq') drawClaim(); if (e.target.id === 'trackq') drawTrackers(); });
  document.addEventListener('submit', async (e) => {
    e.preventDefault();
    if (e.target.id === 'gate') { const f = new FormData(e.target); return unlock(() => gate('', { name: f.get('name'), password: f.get('password') })); }
    if (e.target.id === 'setup') {
      const f = new FormData(e.target);
      if (f.get('password') !== f.get('again')) { $('gatemsg').textContent = 'The passwords do not match'; return; }
      return unlock(() => gate('/setup', { name: f.get('name'), password: f.get('password'), code: f.get('code') }));
    }
    if (e.target.id === 'netform') return saveNets([...nets, new FormData(e.target).get('net')]);
    if (e.target.id === 'accountform') {
      const f = new FormData(e.target), out = e.target.querySelector('[role=status]');
      out.textContent = 'Saving…';
      return send('PUT', 'account', { name: f.get('name'), password: f.get('password'), old: old() }).then(() => { toast('Saved'); drawAccount(); }, (err) => { out.textContent = err.message; });
    }
    if (e.target.id === 'jelly') return jellyIn(e.target);
    if (e.target.id === 'trackform') return saveTracker(e.target);
    if (e.target.id === 'fill') return fill(e.target);
    if (e.target.id === 'captcha') return sendCaptcha(e.target);
    if (e.target.id === 'erase') return eraseTitle(e.target);
    if (e.target.id === 'names') return saveNames(e.target);
    if (e.target.id === 'assign') return saveAssign(e.target);
    if (e.target.id === 'moveone') return moveOne(e.target);
    if (e.target.id === 'bulkform') return runBulk(e.target);
    if (e.target.classList.contains('put')) return putFile(e.target);
    if (e.target.id === 'rules') return saveRules(e.target);
    if (e.target.id === 'profile') return saveProfile(e.target);
    if (e.target.id === 'listform') return saveList(e.target);
    if ('settings' in e.target.dataset) {
      const out = e.target.querySelector('[role=status]'), body = {};
      for (const i of e.target.querySelectorAll('input, select')) {
        if (i.type === 'password' && !i.value) continue;
        if (i.name === 'audio') { body.audio = [...(body.audio || []), i.value]; continue; }
        body[i.name] = i.type === 'number' ? Number(i.value) : ['preferred', 'banned'].includes(i.name) ? i.value.split(',').map((w) => w.trim()) : i.value.trim();
      }
      out.textContent = 'Saving…';
      const again = e.target.dataset.again;
      send('PUT', 'settings', body).then(async () => {
        if (body.audio) loadVoices();
        if (!again) { out.textContent = 'Saved'; return; }
        toast(await send('POST', 'test/' + again).then((r) => r.text, (err) => err.message));
        show(true);
      }).catch((err) => { out.textContent = err.message; });
      return;
    }
    if (e.target.id === 'add') {
      const f = e.target, data = new FormData(f), buttons = f.querySelectorAll('button'), msg = f.querySelector('#addmsg'), seek = e.submitter?.value === 'find';
      buttons.forEach((x) => { x.disabled = true; });
      msg.textContent = 'Adding…';
      try {
        const r = await send('POST', 'add', { kind: f.dataset.kind, tmdb_id: +f.dataset.id, quality: data.get('quality'), dub: data.has('dub'), seasons: data.getAll('season').map(Number), ...(data.get('follow') && { follow: data.get('follow') }), ...(data.get('root') && { root: data.get('root') }), ...(f.dataset.kind === 'movie' && { monitored: data.has('monitored') }) });
        more.text = '';
        if (!f.isConnected) return;
        // A series is searched by seasons, starting with the first selected one.
        const first = data.getAll('season').map(Number).filter((n) => n > 0)[0];
        if (seek && (f.dataset.kind === 'movie' || first)) after = { kind: f.dataset.kind, id: r.id, ...(f.dataset.kind === 'series' && { season: first }) };
        const to = `#${f.dataset.kind === 'movie' ? T('movie') : 'show'}-${r.id}`;
        if ($('win').open) location.hash = to; else location.replace(to);
      } catch (err) { msg.textContent = err.message; buttons.forEach((x) => { x.disabled = false; }); }
      return;
    }
    const out = $('out');
    try {
      const r = await fetch('/api/parse?name=' + encodeURIComponent($('name').value)).then((r) => r.ok ? r.json() : Promise.reject());
      const p = r.release, m = r.match;
      const rows = [['In the library', m ? h`<a class="strong" style="color:var(--link)" href="#${p.seasons.length ? 'show' : 'movie'}-${m.id}">${m.title}</a>${m.confidence === 'likely' && ' (not certain)'}` : 'No match'],
        ['Title', p.title], ['Year', p.year], ['Season', p.seasons.join(', ')], ['Episodes', p.episodes.join(', ')],
        ['Quality', join(p.resolution && p.resolution + 'p', p.source, p.codec, p.hdr && 'HDR', p.dolby_vision && 'Dolby Vision')],
        ['Audio', langs(p.audio)], ['Subtitles', langs(p.subtitles)], ['Tier', r.tier], ['Profiles', r.profiles.map((x) => `${x.name}: ${!x.allowed ? 'not allowed' : x.enough ? 'allowed, good enough' : 'allowed, below the cutoff'}`).join(', ')], ['Points', r.bonus ? `${r.bonus > 0 ? '+' : ''}${r.bonus} from scoring` : 'none from scoring']];
      out.innerHTML = rows.filter((x) => x[1]).map(([k, v]) => h`<div class="row"><span>${k}</span><div>${v}</div></div>`).join('');
    } catch { out.textContent = 'The name could not be parsed.'; }
  });
  const mode = () => Promise.all([api('settings'), api('status'), signed()]).then(([v, x, who]) => { $('out').hidden = !who; $('out').title = who || ''; $('mode').textContent = `Automation: ${join(v.automation && 'new releases', v.auto_missing && T('missing')) || T('off')}. Version ${x.version}${x.update ? ` (new: ${x.update.version})` : ''}, MJMProject`; }, () => {});
  q.addEventListener('input', () => {
    if (location.hash === '#search') show(true); else location.hash = 'search';
  });
  addEventListener('hashchange', () => { walk(); $('win').close(); picked = null; drawPicked(); if (!/^#(search|addmovie|addshow)/.test(location.hash)) q.value = ''; show(location.hash === '#search').then(() => { const what = after; after = null; if (what) openVersions(what); }); });
  // On return to the tab the data is loaded again.
  addEventListener('visibilitychange', () => { if (!document.hidden) cache.clear(); });
  mode();
  Promise.all([loadProfiles(), loadRoots(), loadVoices(), api('settings').then((v) => { if (!v.welcomed && !location.hash) history.replaceState({ step }, '', '#welcome'); })]).catch(() => {}).then(() => show()).then(newsOnce);
}
