"""Makes the pictures for the README in the folder docs: python scripts/pictures/make.py

Needs Pillow, Microsoft Edge and the downloaded English and Russian speech model. Capscribe must not be running: it
starts here with settings of its own. The names and texts in the pictures are in en.json and ru.json.
"""

import json
import math
import os
import shutil
import subprocess
import tempfile
import winreg
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parent.parent
DOCS = PROJECT / "docs"
EDGE = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft/Edge/Application/msedge.exe"

LANGUAGES = ["en", "ru"]
# The sections of the settings window: recognition, dictionary, programs.
SECTIONS = [2, 3, 4]
PROGRAMS = [
    ("Telegram", True, True),
    ("WINWORD", True, False),
    ("Code", True, False),
    ("KeePass", False, False),
    ("Slack", True, True),
    ("firefox", True, False),
    ("firefox / github.com", True, False),
    ("firefox / web.whatsapp.com", True, True),
]

BACKGROUND = '<div class=all style="background:linear-gradient(135deg,#dbe7fb,#c3d6f5)"></div>'
STYLE = """
* { box-sizing: border-box; margin: 0 }
body { overflow: hidden; font-family: "Segoe UI Variable Display", "Segoe UI", sans-serif }
.all { position: absolute; inset: 0 }
.window { position: absolute; border-radius: 9px; box-shadow: 0 0 0 1px #0002, 0 14px 34px #1b2a4a45 }
.message { left: 90px; top: 30px; width: 620px; height: 292px; background: #fff; color: #1b1b1f }
.title { padding: 10px 22px; font-size: 13px; font-weight: 600; color: #4a505b; background: #f4f6f9;
    border-radius: 9px 9px 0 0; border-bottom: 1px solid #e8eaee }
.row { display: flex; gap: 14px; padding: 9px 22px; border-bottom: 1px solid #e8eaee; font-size: 14px }
.row span:first-child { color: #8a909a; min-width: 52px }
.text { padding: 18px 22px; font-size: 18px; line-height: 28px }
.caret { display: inline-block; width: 1.5px; height: 21px; vertical-align: -4px; margin-left: 1px }
.key { position: absolute; left: 44px; top: 362px; width: 124px; height: 50px; border-radius: 11px; background: #fff;
    color: #3a3f49; border: 1px solid #c4cbd6; box-shadow: 0 6px 0 #aeb7c5; font-size: 15px; font-weight: 600;
    display: flex; align-items: center; justify-content: center }
.down { top: 367px; background: #2f63b4; color: #fff; border-color: #28559c; box-shadow: 0 1px 0 #28559c }
"""


def render(folder, name, width, height, body):
    """Draws a page at double size."""
    page, picture = folder / f"{name}.html", folder / f"{name}.png"
    page.write_text(f"<!doctype html><meta charset=utf-8><style>{STYLE}</style>{body}", encoding="utf-8")
    options = ["--headless=new", "--disable-gpu", "--no-first-run", "--hide-scrollbars", "--force-device-scale-factor=2"]
    options += [f"--user-data-dir={folder / f'edge-{name}'}", f"--window-size={width},{height}", f"--screenshot={picture}"]
    subprocess.run([EDGE, *options, page.as_uri()], check=True, capture_output=True, timeout=60)
    return Image.open(picture).convert("RGB")


def banner(folder):
    count, bars = 46, ""
    for number in range(count):
        # The same on both sides, and fading towards the name.
        i, far = min(number, count - 1 - number), abs(number - (count - 1) / 2) / (count / 2)
        syllable = abs(math.sin(i * 0.83)) * 0.75 + abs(math.sin(i * 1.7 + 1)) * 0.35
        word = max(0, min(1, math.sin(i * 0.27 + 0.4) + 0.6))
        half = max(0.05, min(1, syllable * word)) * (0.35 + 0.65 * min(1, far * 1.5)) * 85
        bars += (
            f'<i style="position:absolute;left:{number * 17.4 + 5.5}px;top:{120 - half}px;width:6px;'
            f'height:{max(6, half * 2)}px;border-radius:3px;background:#4ade80;opacity:{0.10 + 0.28 * far:.2f}"></i>'
        )
    return render(folder, "banner", 800, 240, f"""
        <div class=all style="background:#1c1b1f"></div>{bars}
        <div class=all style="background:radial-gradient(ellipse 330px 150px at 50% 50%,#1c1b1f 62%,transparent)"></div>
        <div class=all style="display:flex;align-items:center;justify-content:center;gap:26px">
        <img src="{(PROJECT / 'assets/capscribe.png').as_uri()}" width=104 height=104>
        <span style="font-size:70px;font-weight:600;color:#fff;letter-spacing:-1px;padding-bottom:8px">Capscribe</span>
        </div>""")


@contextmanager
def running(program, environment):
    """The program with its settings window. It may change what starts with Windows, so that is put back."""
    access = winreg.KEY_QUERY_VALUE | winreg.KEY_SET_VALUE
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Run", 0, access) as key:

        def autostart():
            try:
                return winreg.QueryValueEx(key, "Capscribe")
            except FileNotFoundError:
                return None

        before = autostart()
        process = subprocess.Popen([program, "--settings"], env=environment)
        try:
            yield process
        finally:
            process.kill()
            process.wait()
            if before and autostart() != before:
                winreg.SetValueEx(key, "Capscribe", 0, before[1], before[0])


def windows(folder, language, texts, program, model):
    """The sections of the settings window, one behind the other."""
    settings = {
        "language": language,
        "speech_language": language,
        "enter": "per_app",
        "sites": True,
        "auto_update": False,
        "words": texts["words"],
        "replacements": texts["replacements"],
        "apps": [{"name": name, "input": types, "enter": enter} for name, types, enter in PROGRAMS],
    }
    data = folder / "data/Capscribe"
    models = data / "models"
    models.mkdir(parents=True)
    (data / "settings.json").write_text(json.dumps(settings), encoding="utf-8")
    shutil.copy(model, models)
    for name in ["en-es-it-pt", "fr-de", "ja"]:
        (models / f"{name}.picture.tzf.gz").touch()  # only its name is shown
    environment = os.environ | {"LOCALAPPDATA": str(folder / "data"), "SLINT_SCALE_FACTOR": "2"}
    script = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]
    with running(program, environment) as process:
        command = f"& '{HERE / 'windows.ps1'}' {process.pid} '{folder}' {','.join(map(str, SECTIONS))}"
        subprocess.run([*script, command], check=True, timeout=60)

    def window(section, left, top):
        return f'<img class=window src="{section}.png" style="left:{left}px;top:{top}px;width:450px">'

    recognition, dictionary, programs = SECTIONS
    body = BACKGROUND + window(recognition, 24, 26) + window(programs, 175, 178) + window(dictionary, 326, 330)
    return render(folder, "settings", 800, 620, body)


def message(folder, name, texts, is_down=False, is_typed=False, has_caret=True):
    """The scene of the animation, without the strip."""
    row = "<div class=row><span>{}</span><span>{}</span></div>"
    caret = f'<i class=caret style="background:{"#1b1b1f" if has_caret else "none"}"></i>'
    return render(folder, name, 800, 450, f"""{BACKGROUND}
        <div class="window message"><div class=title>{texts["title"]}</div>
        {row.format(*texts["to"])}{row.format(*texts["subject"])}
        <div class=text>{texts["text"] if is_typed else ""}{caret}</div></div>
        <div class="key {"down" if is_down else ""}">Caps Lock</div>""")


def animation(folder, language, texts, file):
    strips = folder / "strips"
    strips.mkdir()
    names = [language, texts["strip"]["program"], texts["strip"]["language"]]
    subprocess.run([PROJECT / "target/release/examples/recording.exe", strips, *names], check=True)
    empty = message(folder, "empty", texts["message"])
    blinked = message(folder, "blinked", texts["message"], has_caret=False)
    pressed = message(folder, "pressed", texts["message"], is_down=True)
    typed = message(folder, "typed", texts["message"], is_typed=True)
    typed_blinked = message(folder, "typed-blinked", texts["message"], is_typed=True, has_caret=False)

    def with_strip(scene, name):
        scene, strip = scene.copy(), Image.open(strips / f"{name}.png").convert("RGBA")
        scene.paste(strip, (360, 694), strip)
        return scene

    frames = [(empty, 500), (blinked, 500), (empty, 300)]
    names = sorted(strip.stem for strip in strips.iterdir())
    frames += [(with_strip(pressed if name.isdigit() else empty, name), 40) for name in names]
    frames += [(typed, 500), (typed_blinked, 500)] * 3
    pictures, durations = zip(*frames)
    pictures[0].save(file, save_all=True, append_images=pictures[1:], duration=durations, loop=0, quality=82, method=4)


def main():
    programs = subprocess.run(["tasklist", "/fi", "imagename eq capscribe.exe"], capture_output=True, text=True).stdout
    if "capscribe.exe" in programs.lower():
        raise SystemExit("Quit Capscribe first.")
    models = sorted((Path(os.environ["LOCALAPPDATA"]) / "Capscribe/models").glob("en-ru-uk.*.tzf.gz"))
    if not models:
        raise SystemExit("Download the model for English in Capscribe first.")
    for what in [[], ["--example", "recording"]]:
        subprocess.run(["cargo", "build", "--release", *what], check=True, cwd=PROJECT)
    program = PROJECT / "target/release/capscribe.exe"
    DOCS.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temporary:
        folder = Path(temporary)
        banner(folder).save(DOCS / "banner.webp", quality=92, method=6)
        texts = {language: json.loads((HERE / f"{language}.json").read_text(encoding="utf-8")) for language in LANGUAGES}
        for language in LANGUAGES:
            (folder / language).mkdir()
            picture = windows(folder / language, language, texts[language], program, models[-1])
            picture.save(DOCS / f"settings-{language}.webp", quality=92, method=6)
        with ThreadPoolExecutor() as pool:
            jobs = [
                pool.submit(animation, folder / language, language, texts[language], DOCS / f"demo-{language}.webp")
                for language in LANGUAGES
            ]
            for job in jobs:
                job.result()


if __name__ == "__main__":
    main()
