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

  // The seeding goal from the tracker or global settings. Meeting one is enough.
  const goalDone = (x, t) => (x.goal_ratio != null && t.ratio >= x.goal_ratio) || (x.goal_hours != null && t.seeding_time >= x.goal_hours * 3600);
  const goal = (x, t) => {
    if (x.goal_ratio == null && x.goal_hours == null) return '';
    const done = goalDone(x, t);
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
      ${num('priority', 'Priority, 1 is the highest', '25', ' max="50"')}${num('min_seeders', 'Minimum seeders', 'from settings')}${num('searches_per_day', 'Searches per 24 hours', 'no limit')}${num('grabs_per_day', 'Downloads per 24 hours', 'no limit')}${num('timeout', 'Wait for an answer (seconds)', '45', ' max="180"')}${num('seed_ratio', 'Seed to ratio', 'from settings')}${num('seed_hours', 'Or seed for hours', 'from settings')}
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
