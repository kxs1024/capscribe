<p align="center"><img src="docs/banner.webp" alt="Capscribe" width="800"></p>

<p align="center">
  <b>Hold Caps Lock, speak, release.</b><br>
  Your words appear where the cursor is.
</p>

<p align="center">
  <a href="https://github.com/kxs1024/capscribe/releases/latest/download/capscribe.exe"><b>Download for Windows</b></a> ·
  <a href="README.ru.md">Русский</a>
</p>

<p align="center"><img src="docs/demo-en.webp" alt="Holding Caps Lock, dictating a message and releasing the key" width="800"></p>

Capscribe is voice typing for Windows. It recognizes speech on your computer, so it works offline and never sends your voice anywhere. It is free and open source, and needs no account or dedicated graphics card.

## Getting started

You need 64-bit Windows 10 or 11 and a microphone.

1. Download [capscribe.exe](https://github.com/kxs1024/capscribe/releases/latest/download/capscribe.exe) (14 MB) and save it in a folder of its own. There is no installer.
2. Run it. Windows may say that it “protected your PC”, because it does not know the program yet. Click **More info**, then **Run anyway**.
3. Choose your language in the window that opens and click **Download**. The speech model takes about 35 MB.
4. When you see **Capscribe is ready**, click a text field, hold Caps Lock and speak. Release the key, and the text appears.

Capscribe starts with Windows. You can turn that off in the settings.

## Keys

| Keys | What happens |
|---|---|
| Hold **Caps Lock** | Records until you release it, up to a minute |
| **Shift + Caps Lock** | Types the text without pressing Enter |
| **Ctrl + Caps Lock** | Types the text and presses Enter |
| **Esc** | Cancels the dictation |
| Tap **Caps Lock** | Turns Caps Lock on or off, as usual |

If you switch to another window while dictating, the text is not typed. To copy the last phrase, right-click the tray icon.

## What else it can do

<p align="center"><img src="docs/settings-en.webp" alt="Settings: speech models, programs and dictionary" width="800"></p>

- **75 languages.** Download the ones you need and switch between them in the tray menu.
- **Dictionary.** Add names and terms that are often misheard.
- **Replacements.** Set up your own: for example, “:” instead of the word “colon”, or your email address instead of “my email”.
- **Enter for chats.** Capscribe can press Enter after the text: always, or only in the programs and on the sites you choose.
- **Interface in 8 languages:** English, German, Spanish, French, Italian, Portuguese, Russian and Chinese.

Click the tray icon to open the settings.

## Privacy

- Recordings stay in memory and are never saved to disk.
- Capscribe goes online only to check for updates and to download them and the speech models, all from GitHub. You can turn off automatic updates.
- There is no telemetry.

## Removing it

Turn off **Start with Windows** in the settings, quit Capscribe from the tray menu, then delete `capscribe.exe`, `capscribe.exe.new` if it is there, and the folder `%LOCALAPPDATA%\Capscribe`.

## If something goes wrong

- **The microphone is not available.** In Windows Settings, search for “Microphone” and allow desktop apps to use it.
- **Anything else.** Please [open an issue](https://github.com/kxs1024/capscribe/issues).

## Credits

Capscribe is inspired by [“Диктатор”](https://github.com/rublisha/diktator) by rublisha and began as its rewrite in Rust.

Speech is recognized by [tinyasr](https://github.com/dkaraush/tinyasr). The other components are listed in [THIRD-PARTY.md](THIRD-PARTY.md).

## Building

You need Rust 1.101 or newer for `x86_64-pc-windows-msvc` and Visual Studio Build Tools with C++ and the Windows SDK.

```
cargo build --release
cargo test --release
```

`cargo test --release -- --include-ignored` runs all tests. They need a microphone, the internet and the downloaded model for English, Russian and Ukrainian.

A release has the tag `v1.2.3` with the version from `Cargo.toml` and two files from `target\publish`: `capscribe.exe` and `update.json`. Both are made by `cargo run --release --example release`.

## License

[GPL-3.0-or-later](LICENSE)
