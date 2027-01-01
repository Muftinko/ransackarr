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
    if (on('cleanup')) { filter['#cleanup'] = b.dataset.cleanup; show(true); }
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
    if (on('stopdone')) twice('Really stop finished?', 'DELETE', 'seeding', undefined, 'Finished torrents deleted');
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
