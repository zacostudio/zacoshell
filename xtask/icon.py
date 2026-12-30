"""ZacoShell 아이콘(crates/zacosh/zacosh.ico)을 그린다. 표준 라이브러리만 쓴다.

    python xtask/icon.py                 아이콘 파일을 다시 만든다
    python xtask/icon.py 미리보기.png     크기별 그림을 한 장에 모아 PNG로도 적는다

그림: 어두운 터미널 바탕에 초록색 Z와 흰 커서. 선은 1/16 칸에 맞춰 16픽셀과 32픽셀에서 또렷하다.
아이콘 파일은 저장소에 들어 있으므로 빌드할 때는 이 스크립트가 필요 없다. 그림을 고칠 때만 돌린다.
"""

import struct
import sys
import zlib
from pathlib import Path

SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
SAMPLES = 4

TOP = (0x2A, 0x35, 0x48)
BOTTOM = (0x12, 0x17, 0x20)
EDGE = (0x4A, 0x5C, 0x7A)
LETTER = (0x5E, 0xE0, 0x8A)
CURSOR = (0xF2, 0xF5, 0xF9)

# Z: 윗줄, 빗금, 아랫줄. 굵기는 1/8.
Z = [
    (0.1875, 0.25), (0.625, 0.25), (0.625, 0.375), (0.375, 0.625), (0.625, 0.625),
    (0.625, 0.75), (0.1875, 0.75), (0.1875, 0.625), (0.4375, 0.375), (0.1875, 0.375),
]
BLOCK = (0.6875, 0.625, 0.8125, 0.75)


def inside(polygon, x, y):
    hit = False
    for index, (x1, y1) in enumerate(polygon):
        x2, y2 = polygon[index - 1]
        if (y1 > y) != (y2 > y) and x < x1 + (y - y1) * (x2 - x1) / (y2 - y1):
            hit = not hit
    return hit


def distance(x, y, inset, radius):
    """둥근 네모의 가장자리까지의 거리. 안쪽이 음수다."""
    half = 0.5 - inset
    dx = abs(x - 0.5) - (half - radius)
    dy = abs(y - 0.5) - (half - radius)
    outside = (max(dx, 0.0) ** 2 + max(dy, 0.0) ** 2) ** 0.5
    return outside + min(max(dx, dy), 0.0) - radius


def sample(x, y, size):
    # 작은 크기에서는 바탕을 끝까지 채운다. 테두리는 적어도 한 픽셀이라 어두운 배경에서도 윤곽이 보인다.
    inset = 1 / 16 if size >= 32 else 0.0
    edge = max(1 / 32, 1 / size)
    d = distance(x, y, inset, 0.2)
    if d > 0:
        return None
    left, top, right, bottom = BLOCK
    if left <= x < right and top <= y < bottom:
        return CURSOR
    if inside(Z, x, y):
        return LETTER
    if d > -edge:
        return EDGE
    return tuple(round(a + (b - a) * y) for a, b in zip(TOP, BOTTOM))


def draw(size):
    """(r, g, b, a)의 줄들. 투명도는 곱하지 않은 값이다."""
    rows = []
    for py in range(size):
        row = []
        for px in range(size):
            total = [0, 0, 0]
            hits = 0
            for sy in range(SAMPLES):
                for sx in range(SAMPLES):
                    color = sample(
                        (px + (sx + 0.5) / SAMPLES) / size,
                        (py + (sy + 0.5) / SAMPLES) / size,
                        size,
                    )
                    if color:
                        hits += 1
                        for channel in range(3):
                            total[channel] += color[channel]
            if hits:
                row.append((*(round(value / hits) for value in total),
                            round(255 * hits / SAMPLES**2)))
            else:
                row.append((0, 0, 0, 0))
        rows.append(row)
    return rows


def png(rows):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    raw = b"".join(b"\0" + bytes(value for pixel in row for value in pixel) for row in rows)
    header = struct.pack(">IIBBBBB", len(rows[0]), len(rows), 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def bitmap(rows):
    """아이콘 안에 넣는 32비트 비트맵: 머리, 아래에서 위로 적은 BGRA, 빈 가림판."""
    size = len(rows)
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels = b"".join(bytes((b, g, r, a)) for row in reversed(rows) for r, g, b, a in row)
    mask = bytes(((size + 31) // 32 * 4) * size)
    return header + pixels + mask


def icon(images):
    out = struct.pack("<HHH", 0, 1, len(images))
    at = 6 + 16 * len(images)
    for size, data in images:
        out += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), at)
        at += len(data)
    return out + b"".join(data for _, data in images)


def sheet(drawn):
    """크기별 그림을 흰 바탕과 검은 바탕에 나란히 놓는다. 작은 것은 네 배로 키운다."""
    tiles = []
    for size, rows in drawn:
        scale = 4 if size < 64 else 1
        tiles.append([[row[x // scale] for x in range(size * scale)]
                      for row in rows for _ in range(scale)])
    height = max(len(tile) for tile in tiles) + 16
    out = []
    for back in (255, 24):
        band = [[] for _ in range(height)]
        for tile in tiles:
            for y in range(height):
                line = tile[y - 8] if 8 <= y < 8 + len(tile) else []
                cells = [(back, back, back, 255)] * 8
                for r, g, b, a in line:
                    cells.append((*(round((c * a + back * (255 - a)) / 255) for c in (r, g, b)),
                                  255))
                cells += [(back, back, back, 255)] * (len(tile[0]) - len(line) + 8)
                band[y] += cells
        out += band
    return png(out)


def main():
    drawn = [(size, draw(size)) for size in SIZES]
    images = [(size, png(rows) if size >= 256 else bitmap(rows)) for size, rows in drawn]
    target = Path(__file__).resolve().parent.parent / "crates" / "zacosh" / "zacosh.ico"
    target.write_bytes(icon(images))
    print(target)
    if len(sys.argv) > 1:
        Path(sys.argv[1]).write_bytes(sheet(drawn))
        print(sys.argv[1])


if __name__ == "__main__":
    main()
