# Converts the fontsource WOFF2 subsets from the installer mockup into TTF for embedding.
# Run: python assets/fonts/convert.py  (needs fontTools + brotli)
import pathlib
from fontTools.ttLib import TTFont
here = pathlib.Path(__file__).parent
src = here.parents[2] / "_dev" / "mockups" / "installer-2026-11" / "_assets"
for name in ["inter-latin-400-normal", "inter-latin-500-normal", "inter-latin-600-normal",
             "inter-latin-700-normal", "inter-latin-800-normal",
             "jetbrains-mono-latin-400-normal", "jetbrains-mono-latin-500-normal"]:
    f = TTFont(src / (name + ".woff2"))
    f.flavor = None
    f.save(here / (name + ".ttf"))
    print(name, (here / (name + ".ttf")).stat().st_size, sorted(f.keys()))

# Subset: Latin-1 plus a few punctuation marks, kerning and tabular figures, no hinting.
from fontTools import subset
for path in sorted(here.glob("*.ttf")):
    opts = subset.Options()
    opts.layout_features = ["kern", "tnum"]
    opts.hinting = False
    opts.drop_tables += ["STAT", "gasp", "prep", "DSIG"]
    opts.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    f = TTFont(path)
    s = subset.Subsetter(opts)
    s.populate(unicodes=list(range(0x20, 0x7F)) + list(range(0xA0, 0x100)) + [0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2026, 0x20AC])
    s.subset(f)
    f.save(path)
    print("subset", path.name, path.stat().st_size)
