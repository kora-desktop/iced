#!/usr/bin/env python3
"""capture.py <pages> [--publish]: records what Firefox draws of every CSS scene, as the reference
the `css` test compares both renderers with.

Write the pages first, without letters (Firefox's text is not what these scenes check):
  ICED_CSS_NO_TEXT=1 ICED_CSS_OUT=<pages> cargo test -p iced_renderer --features css --test css \
    write_pictures -- --ignored
Then run this. Firefox ($FIREFOX, else `firefox`) runs headless with a scratch profile and home,
on WebRender's software rasterizer: it draws the same on every machine, where the GPU one moves
edges by float noise. Each picture is cut from the window with the caret flag, without which
`drawWindow` returns the window's empty background.

For every scene at every scale it writes `<scene>@<scale>.golden` beside this script, in
icetron-golden's format (docs/goldens-store.md in icetron), and keeps the PNG in icetron-golden's
cache. `--publish` also uploads each PNG to the goldens store (needs write access to its bucket,
`$GOLDENS_BUCKET`), where `pull.sh` fetches it from. Then run the test with `ICED_FIREFOX_ALLOW=1`
to record how far each scene may still be from Firefox, and commit both.
"""
import base64, hashlib, json, os, pathlib, shutil, socket, struct, subprocess, sys, tempfile, time, zlib

WIDTH, HEIGHT = 320, 200
SCALES = ['1', '1.25', '1.5', '2']
HERE = pathlib.Path(__file__).resolve().parent
FONT = HERE.parents[3] / 'graphics' / 'fonts' / 'FiraSans-Regular.ttf'
HIDE_TEXT = '<style>*{color:transparent!important;text-shadow:none!important}.t{display:none}</style>'

PREFS = {
    'gfx.webrender.all': True, 'gfx.webrender.software': True, 'layout.css.devPixelsPerPx': '1',
    'layout.css.backdrop-filter.enabled': True, 'ui.prefersReducedMotion': 1, 'layout.scrollbar.side': 0,
    'browser.shell.checkDefaultBrowser': False, 'app.update.enabled': False, 'browser.sessionstore.enabled': False,
    'datareporting.policy.dataSubmissionEnabled': False, 'browser.startup.homepage_override.mstone': 'ignore',
    'browser.aboutwelcome.enabled': False, 'security.fileuri.strict_origin_policy': False,
    'network.captive-portal-service.enabled': False, 'network.connectivity-service.enabled': False,
    'extensions.update.enabled': False, 'widget.use-xdg-desktop-portal': False, 'privacy.resistFingerprinting': False,
}

# The window as WebRender composited it, cut to the page.
DRAWN = r'''
const [width, height, done] = arguments, w = window, browser = w.gBrowser.selectedBrowser.getBoundingClientRect();
w.requestAnimationFrame(() => w.requestAnimationFrame(() => {
  const scale = w.devicePixelRatio, html = "http://www.w3.org/1999/xhtml";
  const all = w.document.createElementNS(html, "canvas");
  all.width = Math.round(w.innerWidth * scale); all.height = Math.round(w.innerHeight * scale);
  const draw = all.getContext("2d", {alpha: false});
  draw.scale(scale, scale);
  draw.drawWindow(w, 0, 0, w.innerWidth, w.innerHeight, "red", draw.DRAWWINDOW_DRAW_CARET | draw.DRAWWINDOW_DRAW_VIEW | draw.DRAWWINDOW_USE_WIDGET_LAYERS);
  const page = w.document.createElementNS(html, "canvas");
  page.width = Math.round(width * scale); page.height = Math.round(height * scale);
  page.getContext("2d", {alpha: false}).drawImage(all, -Math.round(browser.x * scale), -Math.round(browser.y * scale));
  done(page.toDataURL("image/png"));
}));
'''

SETUP = r'''
const [scale, done] = arguments, w = window;
Services.prefs.setStringPref("layout.css.devPixelsPerPx", scale);
w.resizeTo(1000, 800);
for (const id of ["navigator-toolbox", "sidebar-main", "sidebar-box", "notifications-toolbar"]) {
  const e = w.document.getElementById(id); if (e) e.style.display = "none";
}
w.setTimeout(done, 800);
'''


def rgba(png):
    """The pixels of a PNG as Firefox's canvas writes it (8-bit RGB or RGBA, not interlaced)."""
    chunks, at = {}, 8
    while at < len(png):
        n, kind = struct.unpack('>I4s', png[at:at + 8])
        chunks.setdefault(kind, []).append(png[at + 8:at + 8 + n]); at += 12 + n
    w, h, depth, color, _, _, interlace = struct.unpack('>IIBBBBB', chunks[b'IHDR'][0])
    assert depth == 8 and color in (2, 6) and not interlace, 'an unexpected PNG'
    k = 4 if color == 6 else 3; stride = w * k
    raw, out, prev = zlib.decompress(b''.join(chunks[b'IDAT'])), bytearray(), bytearray(stride)
    for y in range(h):
        kind, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a, b = line[i - k] if i >= k else 0, prev[i]
            c = prev[i - k] if i >= k else 0
            if kind == 1: line[i] = (line[i] + a) & 255
            elif kind == 2: line[i] = (line[i] + b) & 255
            elif kind == 3: line[i] = (line[i] + (a + b) // 2) & 255
            elif kind == 4:
                p = a + b - c; pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        prev = line
        out += line if k == 4 else b''.join(bytes(line[x:x + 3]) + b'\xff' for x in range(0, stride, 3))
    return w, h, bytes(out)


def golden(png):
    """icetron-golden's key: the SHA-256 of a prefix, the size and the RGBA pixels."""
    w, h, pixels = rgba(png)
    return hashlib.sha256(b'icetron-golden rgba8\n' + struct.pack('>II', w, h) + pixels).hexdigest(), w, h


def cache():
    base = os.environ.get('ICETRON_GOLDEN_CACHE')
    if base:
        return pathlib.Path(base)
    return pathlib.Path(os.environ.get('XDG_CACHE_HOME') or pathlib.Path.home() / '.cache') / 'icetron-golden'


def main():
    pages_in, publish = pathlib.Path(sys.argv[1]), '--publish' in sys.argv[2:]
    scratch = pathlib.Path(tempfile.mkdtemp(prefix='iced-firefox-'))
    pages = scratch / 'pages'; pages.mkdir()
    for page in sorted(pages_in.glob('*.html')):
        (pages / page.name).write_text(page.read_text() + HIDE_TEXT)
    shutil.copy(pages_in / 'picture.png', pages)
    shutil.copy(FONT, pages)
    profile, home = scratch / 'profile', scratch / 'home'
    profile.mkdir(); home.mkdir()
    port = 28000 + os.getpid() % 900
    (profile / 'user.js').write_text(''.join(f'user_pref("{k}", {json.dumps(v)});\n' for k, v in {**PREFS, 'marionette.port': port}.items()))
    # Nothing of the session: no display, no bus, a home and runtime directory of its own.
    env = {'HOME': str(home), 'PATH': os.environ.get('PATH', ''), 'TMPDIR': str(scratch), 'XDG_RUNTIME_DIR': str(scratch),
           'MOZ_HEADLESS': '1', 'MOZ_HEADLESS_WIDTH': '1600', 'MOZ_HEADLESS_HEIGHT': '1200', 'MOZ_CRASHREPORTER_DISABLE': '1',
           'DBUS_SESSION_BUS_ADDRESS': 'unix:path=/nonexistent'}
    firefox = subprocess.Popen([os.environ.get('FIREFOX', 'firefox'), '--headless', '--no-remote', '--profile', str(profile),
                                '--marionette', '--remote-allow-system-access', 'about:blank'],
                               env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    store, written = cache() / 'rgba8-sha256', []
    store.mkdir(parents=True, exist_ok=True)
    try:
        for _ in range(300):
            try:
                connection = socket.create_connection(('127.0.0.1', port), 1); break
            except OSError:
                time.sleep(.2)
        connection.settimeout(60); stream = connection.makefile('rb'); ids = iter(range(1, 1 << 30))

        def receive():
            n = b''
            while (c := stream.read(1)) != b':': n += c
            return json.loads(stream.read(int(n)))

        def call(name, **params):
            message = json.dumps([0, next(ids), name, params]).encode()
            connection.sendall(str(len(message)).encode() + b':' + message)
            reply = receive()
            if reply[2]: raise RuntimeError(reply[2])
            return reply[3]

        receive(); call('WebDriver:NewSession', capabilities={})

        def chrome(script, *args):
            call('Marionette:SetContext', value='chrome')
            value = call('WebDriver:ExecuteAsyncScript', script=script, args=list(args), scriptTimeout=30000, newSandbox=True)['value']
            call('Marionette:SetContext', value='content')
            return value

        for scale in SCALES:
            chrome(SETUP, scale)
            for page in sorted(pages.glob('*.html')):
                call('WebDriver:Navigate', url=page.as_uri())
                call('WebDriver:ExecuteAsyncScript', script='const d = arguments[0]; document.fonts.ready.then(() => requestAnimationFrame(() => requestAnimationFrame(d)))', args=[])
                png = base64.b64decode(chrome(DRAWN, WIDTH, HEIGHT).split(',', 1)[1])
                key, w, h = golden(png)
                (store / f'{key}.png').write_bytes(png)
                (HERE / f'{page.stem}@{scale}.golden').write_text(f'rgba8-sha256:{key} {w}x{h}\n')
                written.append(store / f'{key}.png')
            print('scale', scale, 'done', flush=True)
    finally:
        os.killpg(firefox.pid, 15); firefox.wait(); shutil.rmtree(scratch, ignore_errors=True)
    if publish:
        bucket = os.environ.get('GOLDENS_BUCKET', 'playtron-dev2-global-goldens')
        for path in written:
            # Write-once: a key that is already there holds the same pixels.
            result = subprocess.run(['aws', 's3api', 'put-object', '--bucket', bucket, '--key', f'rgba8-sha256/{path.name}',
                                     '--body', str(path), '--if-none-match', '*', '--content-type', 'image/png',
                                     '--cache-control', 'public, max-age=31536000, immutable'], capture_output=True, text=True)
            if result.returncode and 'PreconditionFailed' not in result.stderr:
                sys.exit(f'{path.name}: {result.stderr.strip()}')
        print('published', len(written))


main()
