# Bundled resin colours

`apps/slicer-gui/assets/resin_colors.toml` lists, for each bundled resin profile, the
products its maker sells under it and the colours each product comes in (the makers'
own names), with a hex value for how a cured print looks and whether it is translucent.

A profile holds print settings; one profile covers several products (R305). Anycubic's
ABS-Like Resin 2.0, 3.0 and Pro 2 all print with the "ABS-Like Resin" settings, and each
is sold in its own colours. The chooser lists the products under each resin kind (as a
printer series lists its models) and a click uses one; the round swatch beside the Resin
dropdown then offers only the colours that product is sold in (R310). Models and supports
are drawn in the colour picked. Without a pick, a resin shows its first product's first
colour.

## Sources (2026-11-22)

Read from the makers' own stores (their Shopify product data, each product's colour
option):

| Maker | Store | Products listed |
|---|---|---|
| Anycubic | store.anycubic.com | Standard Resin, Standard Resin V2, 16K Standard Resin, ABS-Like Resin 2.0, 3.0 and Pro 2, Plant-Based UV Resin 2.0, Water-Wash Resin+, Water-Wash Resin 2.0, Water-Wash ABS-Like Resin 3.0, DLP Craftsman Resin |
| Elegoo | us.elegoo.com | Standard Resin, Standard Resin V2.0, Rapid Standard, 8K Standard, ABS-Like (and V2.0, V3.0, V3.0+, V3.0 Pro, Ultra, 8K V3.0), Plant-Based and Standard Plant-Based, Water-Washable (and V2.0, ABS-Like, 8K, 8K V2.0, 8K ABS-Like) |
| Sunlu | store.sunlu.com | Standard, Standard Plus, 14K Standard, ABS-Like, Water-Wash Standard, Water-Wash ABS-Like |
| Siraya Tech | siraya.tech | Fast (and Fast Tough, Fast Mecha), Simple, Blu (and Blu Lava), Build, Tenacious (and Easy, Flex 70A, Lava), Craft, Magna, Sculpt, Rebound 55A |
| Resione | resione.com | M68, F69, F80 |
| Monocure 3D | monocure3d.com.au | Proto Rapid Resin (the current rapid resin) |

**Hex values:** Anycubic publishes a hex code for most colours (Gray #7E93A7, HD Gray
#768692, ...); those are used as given. Elegoo's Medium Slate Blue, Slate Blue and Orchid
are CSS colour names, used as such. Every other hex is Sleptic's estimate of a cured
print in that colour, from the name and product photos, not measured.

## Every resin names its products (R307)

Every profile lists its products by name; a profile with one product names that
product (Anycubic's plant-based profile is "Plant-Based UV Resin 2.0"). Where a
maker's current product has a different name from the profile, the product carries
the maker's name: the "Craftsman Resin" profile covers DLP Craftsman Resin,
"Water Wash Resin+" also covers Water-Wash Resin 2.0 and Water-Wash ABS-Like Resin
3.0, and Monocure's "Rapid Resin" is now sold as Proto Rapid Resin.

## Resins added in R307

Only resins whose makers publish print settings were added. Each profile takes the
middle of the published exposure range, the published liquid density and the store's
price per kilogram:

| Profile | Products | Settings from |
|---|---|---|
| Anycubic Tough Resin | Tough Resin Ultra, Tough Resin 2.0 | store page: normal 1.5-3 s, bottom 20-40 s, density 1.05-1.25 |
| Anycubic High Speed Resin | High Speed Resin 2.0 | store page: normal 1.5-2.8 s, bottom 15-25 s |
| Resione SP64 | SP64 Standard Pro | store page: 2-3 s, bottom 40-50 s, density 1.105 |
| Resione Tough74 | Tough74, Tough74 V2 | 2-3 s, bottom 45-65 s, density 1.119 |
| Resione WW123 | WW123 | 2-3 s, bottom 30-60 s, density 1.092 |
| Resione TH-WW | TH-WW | 2.6-3.9 s, bottom 40-60 s, density 1.131 |
| Resione TH-BJD | TH-BJD | 2-3 s, bottom 60-100 s, density 1.129 |
| Resione TH-HR | TH-HR | 3.2-4.8 s, bottom 80-120 s, density 1.138 |
| Resione K+ | K+ | 3.3-5 s, bottom 50-70 s, density 1.105 |

Their product pictures are still to be made (`apps/slicer-gui/assets/pictures/awaiting.txt`).
Elegoo Tough, Siraya Tech Cast, Sunlu High Toughness and Monocure's newer resins were left
out: their makers' settings could not be read.

## Resins added in R317 (the maintainer's 100-resin list)

Products added to existing profiles: Anycubic Standard Resin+ (colours from All3DP's
Anycubic guide), Water-Wash ABS-Like Resin V2 (White, Anycubic store), Sunlu 14K
ABS-Like Resin, Siraya Tech Blu Easy (its own product now).

New profiles (47): Anycubic 14K Texture, High Clear, Rigid 100 and Bio (colours from
Anycubic's store, its hex codes); Sunlu Nylon-Like; Siraya Tech Cast (colours from its
store); Phrozen Aqua Hyperfine, Aqua Clear Plus, ABS-Like, Water-Washable, Speed, Speed
Plus, ONYX Impact Plus, ONYX Rigid Pro 410, Rock-Black Stiff, TR300; Formlabs Standard
V5, Clear V5, Tough 1000/1500/2000, Rigid 4000/10K, High Temp, Flexible 80A, Elastic
50A, Silicone 40A, Castable Wax, Draft, Flame Retardant, Precision Model; Liqcreate
Premium Model, Clear Impact, Deep Blue, Tough-X, Premium Flex, Wax Castable, Dental
Model Pro, Gingiva Mask, Composite-X; Resione TH72, M58, G217, M70 (densities from
Resione's store); eSUN S300, PW100, PH100.

**Their print settings are starting values, not the makers'**: the median of the
catalogue's own profiles of the same kind (Phrozen Speed and Speed Plus use a faster
1.5 s / 20 s). Formlabs resins are made for Formlabs printers and Formlabs publishes no
settings for other printers. Their colours, except Anycubic's and Siraya Tech's, are the
product's usual colour by name, not confirmed. Calibrate before trusting any of them.

## Measured from the makers' photos (R319)

Anycubic's and Elegoo's stores show, for each colour, a photo of a print in that colour
beside the bottle. Each such photo was measured: the white background, the dark bottle
and the label left out, the median of the mid tones of what remains (a lit face, not a
highlight or a shadow). Every proposed change was then checked by eye against its photo.
102 colours were changed, among them Elegoo's "Maroon" (prints coral, #C86E6F, not dark
wine), its "Blue" (a light cyan blue), the Slate Blues and Orchid (soft lavenders),
Anycubic's 16K greys, and every translucent colour (brighter, as light passes through).
Anycubic's published hex codes are swatch values; where its own photos disagree, the photo
was taken, as it is what a print looks like.

Kept as they were: black and white or clear colours (the measure cannot read them), and 18
colours whose photo shows only the bottle or reads murky (translucent reds, Elegoo's neon
Ultra colours, Anycubic Tough Cool Gray, Elegoo 8K Red Clay and 8K ABS-Like Vanilla).
Second pass (R320), each photo checked by eye: Sunlu Standard's 11 coloured "splash"
photos (Dark Grey, Clear Green, Clear Blue, Lemon Yellow, Taro Purple, Mint Green, Sky
Blue, Clear Red, Green, Beige, Sakura Pink) and its ABS-Like Beige; Siraya Tech Lava Grey,
Tenacious Easy Grey, Sculpt Grey, Build Sonic Grey, Simple Grey and Grey V2; Resione
Tough74 Gray, SP64 Medium Gray, TH-HR White Clay and Red Clay, TH-WW Gray, TH-BJD Bronze
and Tea. Sunlu's other photos take in its teal label and brown bottle, and Siraya Tech's
and Resione's others show hands, props or small prints, so those colours were kept.
Phrozen (R321): its product pages carry each colour's code; Aqua 8K (Vanilla #F0E1CD,
Red Clay #AC7866, Snow Grey #D6D6D6), Aqua Hyperfine (Blue, Green, Graphite, Red, Purple),
Aqua Clear Plus and the Aqua 4K series (Mist Grey, Oat White, Blue, Green, the Macaroon
colours) take them. Aqua-Gray 8K's published #242E38 is darker than the print in Phrozen's
own picture, which measures #3D4B5A; the measured value is used. Phrozen's Speed,
ABS-Like, Water-Washable, ONYX and TR resins show no colours on their pages.

Formlabs, Liqcreate and eSUN (R322): Formlabs' "Using Color Resin" support page lists
reference colours (https://formlabs.com/support/Using-Color-Resin/): Standard Resin V5 in
Grey #676C6D, White #EAE9CD, Black #3B3C3C and the premium colours Signal Red, Orange,
Cadmium Yellow, Kelly Green, Cobalt Blue, Royal Purple and Berry Pink (Form Now's list),
Tough 1500 V2 #434548, Tough 2000 #54585B, Rigid 4000 #F1FBFE, Rigid 10K #F2F5FE and
Precision Model #C4A687. Liqcreate: Premium Tough cures milky white, Premium Flex is a
translucent turquoise, Tough-X an opaque black (Liqcreate's descriptions). eSUN, from
retailer listings and All3DP's eSUN guide: S300 in black, dark grey, red, white and yellow;
PH100 in grey, white, black, beige, orange, sky blue, red and transparent; PW100 in red
(its other colours are the line's usual ones). Hex values other than Formlabs' are
estimates by name.

Prusament Resin Tough (R322): Prusa Orange, Rich Black and Anthracite Grey, the colours
on Prusa's product page.

Resellers (R324), each product's photos checked by eye: Phrozen's US store
(us.phrozen3d.com) lists Speed in grey, Water-Washable in Model Gray and Rapid Black,
ABS-Like in Matte Gray and Creamy White, Aqua 4K adding Ivory, TR250LV and TR300 in grey;
its photos show Speed Plus and ONYX Impact Plus black and Nylon Green a translucent pale
green. 3D Printing Canada's Liqcreate photos show Wax Castable blue and Composite-X cream
(Tough-X, Flexible-X, Premium Tough, Premium Flex and Strong-X as already listed).
Atome3D lists Monocure Proto in Black, White, Shark Grey and Clear, as already listed.
Hex values for these are estimates read from the photos.

Also from searches (R324): Formlabs Flame Retardant is grey (McMaster-Carr), Castable Wax
and Elastic 50A translucent (Formlabs' resin version history), Draft grey; Liqcreate
Premium Model a matte skin/peach colour, Dental Model Pro in grey and beige, Gingiva Mask
pink, Clear Impact transparent (Liqcreate's and retailers' descriptions).

Still estimates by name: the other Formlabs, Liqcreate and eSUN resins, the other Prusa
resins,
the Phrozen resins just named, and the colours above that were kept.

## Not confirmed (best available)

Phrozen (its site has no readable product data; Aqua 8K's four colours are from Phrozen's
page), Prusa, Liqcreate, eSUN and Sunlu Plant-Based: the colour in the product's name or
the line's usual colours. Check these against the makers' pages before a release.
