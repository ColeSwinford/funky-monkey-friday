# Funky-Monkey-Friday (Rust Edition)

An open-source, configurable Discord bot that alerts your server when it's Funky Monkey Friday — rewritten in Rust using `serenity`, `songbird`, and `symphonia` (original Python bot by [ColeSwinford/funky-monkey-friday](https://github.com/ColeSwinford/funky-monkey-friday)).

<sub>Now with 100% more screaming and zero Python/FFmpeg runtime dependencies.</sub>

![Funky Monkey Friday Bot](<./FunkyMonkeyGifs/tenor (96).gif>)

## Features

* **Friday Alerts:** Posts a random monkey GIF from [`/FunkyMonkeyGifs`](./FunkyMonkeyGifs) to a configured channel at a configured time (IANA timezone aware via `chrono-tz`).
* **Banana Economy:** Collect daily bananas and gamble them on a 50/50 coin flip, persisted atomically to `users.json`.
* **Voice Ambush:** Randomly joins a configured voice channel (configurable % chance/hour) to play a sound effect from [`/sounds`](./sounds) using native Rust audio decoding (`symphonia`) + Discord DAVE E2EE (`songbird` + `davey`) and disconnects immediately.

## Commands

### 🍌 Banana Economy (Everyone)

* `!daily` - Claim your free daily 100 bananas (24h cooldown).
* `!balance` - Check your current stash.
* `!gamble <amount>` - Bet bananas on a 50/50 coin flip. Type `all` to go all in.

### Configuration (Admins Only)

* `!config` - Interactive wizard to set the Friday **text** alert time and timezone (e.g. `US/Eastern`, `UTC`, `America/New_York`).
* `!voicecfg` - Setup the **voice** ambush (Target Channel + Mode + Hourly Chance).
    * **Modes:** `friday` (Friday only), `always` (Every day), `off` (Disable).
* `!test` - Trigger an immediate text alert (verifies permissions and GIFs).
* `!testvoice` - Trigger an immediate voice alert (verifies audio playback).

*Interactive command prompts time out after 60 seconds.*

## Setup & Requirements

1. **Environment:**
   * **Docker** (recommended), or
   * **Local Rust build:** Rust toolchain (`1.83+`), `cmake`, and a C/C++ compiler (MSVC on Windows, `gcc`/`clang` + `pkg-config` on Linux) to build bundled `libopus`. No runtime FFmpeg installation is required.
2. **Discord Permissions:** Enable the **Message Content Intent** in the Discord Developer Portal. Grant the bot role:
    * `View Channels`
    * `Send Messages` & `Read Message History`
    * `Embed Links` & `Attach Files`
    * `Mention @everyone, @here, and All Roles`
    * `Connect` & `Speak`

    Permissions Integer: `3394560`

## Running Locally (Cargo)

```powershell
$env:DISCORD_TOKEN="YOUR_TOKEN"
cargo run --release
```

## Deploy with Docker

Replace `YOUR_TOKEN` with your actual Discord Bot Token:

```bash
docker rm -f funky_monkey_friday 2>/dev/null || true && \
DISCORD_TOKEN=YOUR_TOKEN docker compose up -d --build
```

## Privacy & Legal

- **Data Storage:** This bot stores server configurations (`config.json`) and user economy balances (`users.json`) locally in JSON files.
- **Disclaimer:** Images, GIFs, and sound files are from the upstream repository.
