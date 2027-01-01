# Third-party components

- [“Диктатор”](https://github.com/rublisha/diktator) by rublisha — GPL-3.0. Capscribe is inspired by this program and began as its rewrite in Rust.
- [tinyasr](https://github.com/dkaraush/tinyasr) by dkaraush and contributors — Apache-2.0, text in `third_party/tinyasr/LICENSE`. Recognizes speech. The source code is in `third_party/tinyasr` ([revision 82df8aa](https://github.com/dkaraush/tinyasr/tree/82df8aaa266baacd80f54f80459028dd24e55b31), small changes are marked with “for Capscribe”). The speech models come from there too, through [our fork](https://github.com/kxs1024/tinyasr). The data they were trained on is described in its [License section](https://github.com/dkaraush/tinyasr/blob/82df8aaa266baacd80f54f80459028dd24e55b31/README.md#license).
- [Silero VAD](https://github.com/snakers4/silero-vad) — MIT, text in `third_party/LICENSE-Silero.txt`. The model `assets/silero_vad.onnx.gz` tells speech from silence.
- [Slint](https://slint.dev) — used under GPL-3.0. The settings window and the tray icon.

All components with their license texts are in `assets/licenses.txt`, which also opens from the settings of the program. The versions of the Rust libraries are in `Cargo.lock`.
