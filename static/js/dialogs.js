  const loadHealth = async () => { cache.delete('health'); try { health = await api('health'); } catch (e) { health = { error: e.message }; } if ($('health')) $('health').innerHTML = healthView(); };
  const REASON = { daily: 'automatic', manual: T('manual'), update: 'before an update', restore: 'before a restore' };
  const address = (name, value) => h`<label class="field wide">${name}<input class="address" readonly value="${value}"></label>`;
  const finder = (kind, m, all) => h`<button class="pill" data-find='${JSON.stringify({ kind, id: m.id, all: !!all })}'>Interactive search</button>`;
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
      const files = d.movie ? [d.movie].filter((m) => m.file) : d.episodes.filter((e) => e.file && (what.season == null || e.season === what.season) && (what.episode == null || e.number === what.episode));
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
  const fileInfo = (v) => v && h`${fact('Video', videoText(v))}${fact('Audio', v.audio.length > 0 && v.audio.map((t) => h`<div>${join(track(t.language), [t.codec, t.channels].filter(Boolean).join(' '))}</div>`))}${fact('Subtitles in the file', v.subtitles.length > 0 && h`${v.subtitles.map(track).join(', ')}${v.image_subtitles && h`<div class="small sub">Includes image subtitles, may cause conversion</div>`}`)}${fact('Length', v.seconds > 59 && Math.round(v.seconds / 60) + ' min')}`;
  const change = (kind, m) => h`<form class="opts" data-change="${kind}/${m.id}"><label>Quality<select name="quality">${choices(QUALITY, m.want_quality || 'any')}</select></label><label class="check"><input type="checkbox" name="dub"${m.want_dub && new Html(' checked')}>Require audio: ${heard()}</label>${kind === 'series' && h`<label>Monitor <select name="follow"><option value="">${m.follow ? 'Selected episodes' : 'Custom selection'}</option>${choices(FOLLOW, m.follow)}</select></label>`}<span class="small sub" role="status"></span></form>`;
  // The bar of a detail, modelled on Radarr and Sonarr.
  const tools = (kind, m, all) => [h`<button class="pill" data-fresh="${kind}/${m.id}">Refresh and scan</button>`, !m.file && h`<button class="pill" data-seek="${kind}/${m.id}">${kind === 'movie' ? 'Search for the movie' : 'Search missing'}</button>`, finder(kind, m, all), watch(kind, m), h`<button class="pill" data-names="${kind}/${m.id}" data-title="${m.title}">Rename preview</button>`, h`<button class="pill" data-files="${kind}/${m.id}" data-title="${m.title}">Manage files</button>`, h`<button class="pill" data-delete="${kind}/${m.id}" data-title="${m.title}">Delete</button>`];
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
  const SORT = { title: 'By name', year: 'Newest release', added: 'Recently added', seen: 'Last watched', size: 'Largest' };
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
    const out = form.querySelector('[role=status]'), b = form.querySelector('button'), data = new FormData(form), ids = data.getAll('film').map(Number), bad = [];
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
    $('winbody').innerHTML = h`<form id="profile" data-id="${id}"><div class="fields"><label class="field">Name<input name="name" value="${p.name}" maxlength="40" autocomplete="off" required></label><label class="field">Cutoff, no upgrades beyond it<select name="cutoff">${choices(name, p.cutoff)}</select></label><label class="field">Minimum points from scoring<input name="min_score" type="number" step="1" value="${p.min_score}"></label><label class="field">Max movie size in GB<input name="max_movie_gb" type="number" min="0" step="any" value="${p.max_movie_gb ?? ''}" placeholder="from settings"></label><label class="field">Max episode size in GB<input name="max_episode_gb" type="number" min="0" step="any" value="${p.max_episode_gb ?? ''}" placeholder="from settings"></label><p class="small sub wide">Leave empty to use the general size limit. Enter 0 for no limit.</p></div>
      <h3 class="dayline">Allowed qualities, best on top</h3><div id="tiers">${order.map((t) => h`<div class="tier" data-tier="${t}"><label class="check grow"><input type="checkbox"${p.allowed.includes(t) && new Html(' checked')}>${name[t]}</label><button type="button" class="link" data-move="-1" aria-label="Shift ${name[t]} up">↑</button><button type="button" class="link" data-move="1" aria-label="Shift ${name[t]} down">↓</button></div>`)}</div>
      <div class="acts tools"><button class="pill blue">Save</button></div><p class="small" role="status"></p></form>`;
    if (!$('win').open) $('win').showModal();
  };
  const putProfiles = async (list) => { await send('PUT', 'profiles', list); await loadProfiles(); };
  const saveProfile = async (f) => {
    const out = f.querySelector('[role=status]'), all = (await api('profiles')).profiles, allowed = [...f.querySelectorAll('.tier')].filter((x) => x.querySelector('input').checked).map((x) => x.dataset.tier);
    const optNum = (k) => { const v = f.elements.namedItem(k).value.trim(); return v === '' ? undefined : Number(v); };
    const p = { id: f.dataset.id || 'p' + Date.now().toString(36), name: f.elements.namedItem('name').value.trim(), allowed, cutoff: f.elements.namedItem('cutoff').value, min_score: Math.round(Number(f.elements.namedItem('min_score').value)), max_movie_gb: optNum('max_movie_gb'), max_episode_gb: optNum('max_episode_gb') };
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

