# yap

yap is an IRC client for Windows, macOS, Linux and the web browser.

- Dark theme. Panels dock, split and tab, and yap remembers your layout.
- Image links show inline and video links show a poster. You click to load a preview, or tell yap to always load previews from a site or in a channel.
- Services support: SASL PLAIN/EXTERNAL; NickServ identify, register, verify and regain; ChanServ; Undernet X (login on connect, LOGIN with TOTP, channel commands); QuakeNet Q (CHALLENGEAUTH login, hidden host, channel commands).
- On the desktop, passwords go in your system keyring. The browser keeps them in memory until you reload or close the tab.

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

### Updates

The desktop app checks for a signed GitHub release when it starts, at most once per day after a successful check. You can turn this off in **Settings**, or check manually from **Help → Check for Updates…**. Nothing installs until you choose **Update and Restart**.

- A Linux AppImage replaces itself and restarts. The file must be in a folder you can write to.
- A Windows setup install runs the new installer and restarts. A portable zip does not install updates in place.
- On macOS, download the new DMG from the update dialog and replace the app yourself. Source builds also update manually. The browser app updates through the website.

**Release setup:** Add the complete two-line, passwordless yap Minisign private key file as the `YAP_UPDATE_KEY` Actions secret on `binpas/yap`. It must match `packaging/update.pub`. Do not use the fwidi key or commit the private key. Tag builds sign the update manifest and verify the signature before publishing installers. Every in-app install checks both the manifest signature and the downloaded installer's size and SHA-256.

## QuakeNet

Select **QuakeNet** in **Add Network** to use `irc.quakenet.org:6667` and Q services. Enter your Q account and password to log in at connect time. After you connect, you can open the login form with `/auth` or **Q Login** in the Services panel. `/q <command>` sends a command to Q. Use **Register** in the Services panel to [create a Q account](https://www.quakenet.org/help/q/how-to-register-an-account-with-q).

The preset does not encrypt the connection. [CHALLENGEAUTH](https://www.quakenet.org/development/challengeauth) uses HMAC-SHA-256 so yap does not send your password; it does not encrypt the rest of the IRC traffic. The **Hide my host** option requests `+x` after login. Select **None** under **Login** if you do not have a Q account.

## Configuration

The desktop app keeps `config.toml` and `layout.json` in your config folder (`~/.config/yap` on Linux). Set `YAP_CONFIG_DIR` to use another folder. The web app keeps them in the browser's local storage.

## Web gateway

The web app runs in your browser, and browsers cannot open plain IRC connections. When a network has a `wss://` address, yap connects to it directly. For all other networks, yap uses `yap-gateway`, a small server that you run yourself. It passes IRC lines between the browser and the network, and it loads link previews for the web app.

The gateway connects only to the networks in its config file. Copy `packaging/gateway/gateway.example.toml`, edit it, and start the gateway:

```sh
cargo run --release -p yap-gateway -- gateway.toml
```

The config file path can also come from the `YAP_GATEWAY_CONFIG` environment variable. With no path, the gateway reads `gateway.toml` in the current folder. Set `RUST_LOG` (for example `RUST_LOG=debug`) for more log output. The gateway never writes the IRC lines to the log.

Run the gateway behind HTTPS, because the web app on GitHub Pages can only connect to secure addresses. With [Caddy](https://caddyserver.com/), this Caddyfile is sufficient:

```
gw.example.org {
    reverse_proxy 127.0.0.1:8080
}
```

Set `trust_proxy = true` in the gateway config when it runs behind Caddy or nginx. The gateway then gets each user's IP address from the proxy. Put the address of your web app (for example `https://binpas.github.io`) in `allowed_origins`, so other web sites cannot use your gateway.

In the yap web app, open **Settings** and set the gateway URL to your address, for example `https://gw.example.org`.

Networks limit the number of connections from one IP address, and all users of your gateway share its address. Ask the staff of each network for a WebIRC block. Put the password they give you in `webirc_password` for that network. The network then sees the real IP address of each user. Without a WebIRC block, the gateway puts each user's IP address (in hex) in the ident field, so the network staff can still tell the users apart.

### Docker

```sh
docker build -f packaging/gateway/Dockerfile -t yap-gateway .
docker run -d -p 127.0.0.1:8080:8080 -v "$PWD/gateway.toml:/etc/yap/gateway.toml:ro" yap-gateway
```

In Docker, set `listen = "0.0.0.0:8080"` in your config file.
