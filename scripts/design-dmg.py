"""Author the static Finder assets, offline from packaging and signing.

Run with Python 3.12, ds-store 1.3.4, mac-alias 2.2.4, Pillow 13.0.0 and
resvg-py 0.5.0. Commit both outputs together. No build needs these packages.
"""
import datetime
import io
import tomllib
from pathlib import Path

from ds_store import DSStore
from mac_alias import Alias, TargetInfo, VolumeInfo
from PIL import Image, ImageDraw, ImageFont
from resvg_py import svg_to_bytes

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
OUT = ASSETS / "dmg"
CONFIG = tomllib.loads((ROOT / "crates/launcher/Cargo.toml").read_text())
DMG = CONFIG["package"]["metadata"]["packager"]["dmg"]
WIDTH, HEIGHT = DMG["windowSize"]["width"], DMG["windowSize"]["height"]
APP, FOLDER = DMG["appPosition"], DMG["appFolderPosition"]
BACKGROUND = Path(DMG["background"]).name


def artwork():
    # Render at triple size, then downsample to Finder's 1:1 canvas.
    paper = Image.new("RGB", (3 * WIDTH, 3 * HEIGHT), "#e4ebde")
    draw = ImageDraw.Draw(paper)

    def place(svg, x, y, size):
        pixels = svg_to_bytes(svg_string=svg, width=size * 3, height=size * 3)
        layer = Image.open(io.BytesIO(pixels)).convert("RGBA")
        paper.paste(layer, (3 * x, 3 * y), layer)

    # The sprig without the dark rounded square of the app icon.
    icon = (ASSETS / "app-icon.svg").read_text()
    sprig = icon[icon.index("<g "):]
    place('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">' + sprig,
          WIDTH - 214, -35, 182)
    font = ImageFont.truetype(ASSETS / "fonts/Inter-Bold.ttf", 3 * 34)
    draw.text((3 * 44, 3 * 48), "Hedgerow", font=font, anchor="lt", fill="#14241a")
    draw.line((132, 336, 3 * (WIDTH - 44), 336), fill="#bed7b7", width=3)

    x, y = (APP["x"] + FOLDER["x"]) // 2, APP["y"]
    arrow = (ASSETS / "icons/arrow-right.svg").read_text()
    place(arrow.replace("#000000", "#2f5f35"), x - 32, y - 32, 64)
    paper.resize((WIDTH, HEIGHT), Image.Resampling.LANCZOS).save(OUT / BACKGROUND)


def layout():
    # Resolve by volume and path. No machine-specific file ID or build directory.
    epoch = datetime.datetime(1904, 1, 1, tzinfo=datetime.timezone.utc)
    alias = Alias(
        volume=VolumeInfo("Hedgerow", epoch, b"H+", 0, 0, b"\0\0",
                          posix_path="/Volumes/Hedgerow"),
        target=TargetInfo(0, BACKGROUND, 0xffffffff, 0xffffffff, epoch,
                          b"\0" * 4, b"\0" * 4, folder_name=".background",
                          carbon_path=f"Hedgerow:.background:\0{BACKGROUND}",
                          posix_path=f"/.background/{BACKGROUND}"),
    )
    with DSStore.open(str(OUT / "finder-layout.bin"), "w+") as store:
        store["."]["vSrn"] = ("long", 1)
        store["."]["bwsp"] = dict(
            WindowBounds=f"{{{{120, 120}}, {{{WIDTH}, {HEIGHT}}}}}",
            ShowStatusBar=False, ShowPathbar=False, ShowToolbar=False,
            ShowTabView=False, ShowSidebar=False, ContainerShowSidebar=False,
        )
        store["."]["icvp"] = dict(
            viewOptionsVersion=1, arrangeBy="none", iconSize=112.0,
            textSize=13.0, labelOnBottom=True, showItemInfo=False,
            showIconPreview=False, gridSpacing=100.0, gridOffsetX=0.0,
            gridOffsetY=0.0, scrollPositionX=0.0, scrollPositionY=0.0,
            backgroundType=2, backgroundImageAlias=alias.to_bytes(),
        )
        store["."]["vstl"] = ("type", b"icnv")
        store["Hedgerow.app"]["Iloc"] = (APP["x"], APP["y"])
        store["Applications"]["Iloc"] = (FOLDER["x"], FOLDER["y"])


if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    artwork()
    layout()
