"""The canned state and devices use the 11 channels of before Potato size (6 Dec 2026: 6 inputs, V1-V3, B1-B2).
Pages since then have 16 slots (8 inputs, V1-V5, B1-B3) and a layout that says which are in use.
These move the old channels onto those slots, the way a real 16-slot BananaSplit sends them."""
import copy

SLOT = [0, 1, 2, 3, 4, 5, 8, 9, 10, 13, 14]  # old channel index -> slot
LAYOUT = {'strips': 6, 'v': 3, 'b': 2}


def bus16(bits):
    """Old bus bits (V1 V2 V3 B1 B2) -> the page's bus bits (V1-V5, B1-B3)."""
    return sum(1 << (SLOT[6 + b] - 8) for b in range(5) if bits >> b & 1)


def sixteen(chs, blank):
    out = [None] * 16
    for i, c in enumerate(chs): out[SLOT[i]] = c
    return [blank(k) if c is None else c for k, c in enumerate(out)]


def state(s):
    """A state with 11 channels, changed in place to 16 slots."""
    for c in s['ch']:
        if c['strip']: c['routes'] = bus16(c['routes'])
    old = s['ch']
    s['ch'] = sixteen(old, lambda k: dict(copy.deepcopy(old[5 if k < 8 else 10]), name='', link=False, apps=[]))
    s['layout'] = dict(LAYOUT)
    if 'playTo' in s: s['playTo'] = bus16(s['playTo'])
    return s


def devices(d):
    """The /api/devices answer for 11 channels, changed in place to 16 slots."""
    d['ch'] = sixteen(d['ch'], lambda k: {'id': '', 'cable': {'on': False, 'name': ''}, 'conn': [], 'connect': []})
    for x in d.get('play', []) + d.get('rec', []):
        if x['ch'] >= 0: x['ch'] = SLOT[x['ch']]
    return d


assert bus16(0b11111) == 0b01100111 and sixteen(list(range(11)), lambda k: None)[13] == 9
