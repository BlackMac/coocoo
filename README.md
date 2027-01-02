<p align="center"><img src="src-tauri/icons/icon.svg" width="72" height="72" alt=""></p>

<h1 align="center">Coocoo</h1>

<p align="center">Say what should happen in your software projects. A team of AI agents does the work
on your own computers and comes to you for decisions.</p>

<p align="center"><a href="https://coocoo.dev">coocoo.dev</a> · <a href="https://github.com/BlackMac/coocoo/releases/latest">Download</a> · <a href="#quick-start">Quick start</a> · <a href="#documentation">Documentation</a></p>

<p>
<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/overview-light.webp">
  <img src="docs/screenshots/overview-dark.webp" width="100%" alt="The overview of Coocoo: at the top, under “Needs you”, a decision with a recommended answer and a pull request to merge. Below, two computers and the agents at work.">
</picture>
</p>

Coocoo runs [omp](https://github.com/can1357/oh-my-pi) coding agents side by side, on your laptop and on any
number of servers, and shows all of them on one screen. It is a small daemon with a web interface; you open it
in the desktop app, in a browser or on your phone. Free and open source.

## What it is good for

- **Hand over a whole task.** Each project has a coordinator. You tell it what you want; it starts agents, gives
  them the work and reports back.
- **See only what needs you.** Questions, decisions and failures from every computer come in one list, *Needs you*.
- **Many agents, no mess.** An agent can get its own git worktree and branch. You read the diff, commit, merge or
  open a pull request from the same window.
- **Let it run.** Close the window and the agents carry on. At a usage limit they wait and then continue by
  themselves.

## A look around

The real interface of version 0.33.0, with invented projects.

**The coordinator** splits the job, hands it out and tells you how far it is.

<p>
<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/coordinator-light.webp">
  <img src="docs/screenshots/coordinator-dark.webp" width="100%" alt="Chat with the coordinator of a photo app. It was asked for a paid plan and started two agents, which are listed beside the chat.">
</picture>
</p>

**Every agent** has a chat, and beside it its changes, files, browser and terminal.

<p>
<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/changes-light.webp">
  <img src="docs/screenshots/changes-dark.webp" width="100%" alt="An agent builds a checkout. On the left its chat, on the right the diff of its branch with a button to merge it.">
</picture>
</p>

**The Feed** says in plain words what is finished, over all projects.

<p>
<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/feed-light.webp">
  <img src="docs/screenshots/feed-dark.webp" width="100%" alt="The Feed: posts about invoices by e-mail and bookings that guests can move, and a list of small changes.">
</picture>
</p>

**The Swarm** draws who works with whom, on all your computers.

<p>
<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/swarm-light.webp">
  <img src="docs/screenshots/swarm-dark.webp" width="100%" alt="The Swarm: the agents of seven projects on two computers as a network, each group around its coordinator, and one coordinator that leads the others.">
</picture>
</p>

**On your phone** it is the same Coocoo.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/phone-needs-light.webp">
    <img src="docs/screenshots/phone-needs-dark.webp" width="40%" alt="“Needs you” on a phone: a decision with two answers, one of them recommended.">
  </picture>
  &nbsp;
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/phone-chat-light.webp">
    <img src="docs/screenshots/phone-chat-dark.webp" width="40%" alt="The chat with a coordinator on a phone.">
  </picture>
</p>

## Quick start

**You need** `git` and [omp](https://github.com/can1357/oh-my-pi) on every computer that runs agents, and a Claude or
ChatGPT subscription or an API key. Coocoo brings no AI model. Install omp, start it once and log in with `/login`:

```sh
curl -fsSL https://omp.sh/install | sh    # macOS, Linux
irm https://omp.sh/install.ps1 | iex      # Windows, in PowerShell
```

**On your computer:** download the app from the [latest release](https://github.com/BlackMac/coocoo/releases/latest):
`.dmg` for macOS, `.deb` or `.AppImage` for Linux, `.exe` for Windows. Open it, add a project and tell its
coordinator what should happen.

**On a server** (Linux or macOS), install the `coocoo` binary to `~/.local/bin` and start it:

```sh
curl -fsSL https://coocoo.dev/install.sh | sh
coocoo serve --listen 0.0.0.0:7421    # without --listen only this computer can open it
coocoo pair                           # in a second terminal: link and QR code
```

Paste that link into *Hosts & Settings → Add host* in the app, and the server's agents appear beside your own. The
app can also do all of this for you over SSH, on the *SSH* tab there.

**On your phone:** switch on *Hosts & Settings → Web & phone access*, press *QR code* and scan it. It works in the same
network, and on the road with a VPN such as Tailscale.

More on installing, linking and settings: [docs/CONFIGURATION.md](docs/CONFIGURATION.md).

## Good to know first

- **Agents run as your user** and can reach what you can reach. Give them a computer you trust them with. What an
  agent reads goes to your model provider.
- **A coordinator merges on its own judgement** unless you tell it otherwise. One rule in its settings keeps every
  merge for you: [how](docs/COORDINATORS.md#keep-merges-to-yourself).
- **Coocoo is free, the agents are not.** They use your subscription or key, and several use it up faster than one.
- **Connections are not encrypted** and there is one access token per computer. Use Coocoo in a network you trust,
  over a VPN or through SSH.
- **Only omp.** Coocoo does not start Claude Code, Codex or other agents.
- **Linux and macOS are in use, Windows is not.** The Windows app is built with every release, but nobody has tried
  it by hand, and terminals do not work there.

All known limits: [docs/CONFIGURATION.md](docs/CONFIGURATION.md#known-limitations).

## Documentation

- **[Guide](docs/GUIDE.md):** everything you can do, view by view
- **[Coordinators and the Improver](docs/COORDINATORS.md):** how they work, their rules, one coordinator for all projects
- **[Setup and configuration](docs/CONFIGURATION.md):** hosts, phone, `config.toml`, your own buttons, assistants, limits
- **[Development](docs/DEVELOPMENT.md):** building, releases, measured memory and sizes
- **[Architecture](docs/ARCHITECTURE.md)** and **[protocol](docs/PROTOCOL.md):** how it is built, every method and event

## Development

A Rust workspace (`crates/`), a Svelte 5 interface (`ui/`) and a Tauri 2 desktop app (`src-tauri/`). To build and
try the daemon from source:

```sh
(cd ui && npm ci && npm run build)
cargo build --release -p coocoo-cli    # → target/release/coocoo
```

The rest is in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## License

[MIT](LICENSE). `crates/omp-rpc` is vendored from oh-my-pi (MIT), see [VENDORED.md](crates/omp-rpc/VENDORED.md).
