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
