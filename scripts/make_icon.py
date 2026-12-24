import os
from PIL import Image, ImageDraw, ImageFont

size = 1024
img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
draw = ImageDraw.Draw(img)

# Светлая матовая карточка с закруглением, как в видео
draw.rounded_rectangle([48, 48, size - 48, size - 48], radius=220, fill=(242, 242, 246, 255))
draw.rounded_rectangle([68, 68, size - 68, size - 68], radius=200, outline=(255, 255, 255, 255), width=10)

font_candidates = [
    r"C:\Windows\Fonts\segoeuib.ttf",
    r"C:\Windows\Fonts\arialbd.ttf",
]
font = None
for path in font_candidates:
    if os.path.exists(path):
        font = ImageFont.truetype(path, 540)
        break
if font is None:
    font = ImageFont.load_default()

letter = "R"
bbox = draw.textbbox((0, 0), letter, font=font)
tw = bbox[2] - bbox[0]
th = bbox[3] - bbox[1]
tx = (size - tw) // 2 - bbox[0]
ty = (size - th) // 2 - bbox[1] - 58

draw.text((tx, ty), letter, fill=(20, 20, 24, 255), font=font)
draw.rounded_rectangle([320, 740, 704, 792], radius=26, fill=(20, 20, 24, 255))

img.save("app-icon.png")
