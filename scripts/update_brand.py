"""Regenerate the checked-in desktop icons from the supplied originals (Pillow)."""
from pathlib import Path
from shutil import copyfile

from PIL import Image, ImageFilter

root = Path(__file__).resolve().parents[1]
desktop = root / "desktop"
with Image.open(root / "lite-mail-logo.png") as logo:
    if logo.size != (1024, 1024):
        raise ValueError("Expected a 1024 × 1024 brand image")
    logo.resize((192, 192), Image.Resampling.LANCZOS).save(
        desktop / "ui/lite-mail-logo.png"
    )
    # Trim only the warm-white margin. 48 px scales evenly to 16 and 24 px.
    small = logo.crop((68, 68, 956, 956)).resize((48, 48), Image.Resampling.LANCZOS)
    small.filter(ImageFilter.UnsharpMask(1, 110, 3)).save(
        desktop / "ui/lite-mail-small.png"
    )
copyfile(root / "lite-mail-logo.ico", desktop / "icons/icon.ico")
