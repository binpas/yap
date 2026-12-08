# yap

yap is an IRC client for Windows, macOS, Linux and the web browser.

- Dark theme. Panels dock, split and tab, and yap remembers your layout.
- Image links show inline and video links show a poster. You click to load a preview, or tell yap to always load previews from a site or in a channel.
- Services support: SASL PLAIN/EXTERNAL; NickServ identify, register, verify and regain; ChanServ; Undernet X (login on connect, LOGIN with TOTP, channel commands); QuakeNet Q (CHALLENGEAUTH login, hidden host, channel commands).
- On the desktop, passwords go in your system keyring. In the browser, yap keeps them only until you close the tab.

## Build

You need Rust (stable). On Linux, install the build packages first:

```sh
packaging/linux/install-build-deps.sh   # Debian/Ubuntu
make            # release build: target/release/yap
make test       # unit and integration tests
cargo run -p yap
```

### Web version

The web build needs the pinned nightly toolchain, because GPUI uses wasm threads there:

```sh
rustup toolchain install nightly-2026-12-01 --component rust-src --target wasm32-unknown-unknown
make web                                   # writes build/web
python3 -m http.server 8000 -d build/web  # open http://127.0.0.1:8000/
```

If the page stays empty in your browser, add `?renderer=webgl` to the address. yap then draws with WebGL2 and not WebGPU.

### Packages

- Linux AppImage: `make appimage` (needs `appimagetool`; set `APPIMAGETOOL` to its path).
- Windows, macOS and the web app are built by `.github/workflows/build.yml`.

## Configuration

The desktop app keeps `config.toml` and `layout.json` in your config folder (`~/.config/yap` on Linux). Set `YAP_CONFIG_DIR` to use another folder. The web app keeps them in the browser's local storage.
