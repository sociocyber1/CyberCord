# Seed-Generator: plants from seeds

![Inside a tomato seed](img/seed-inside.svg)

**Seed-Generator** is about how a tiny seed becomes a plant, why its shape
looks like a fractal, and whether seeds can be made by a machine. The running
example is the tomato, which you can grow at home in hydroponics. A plant is a
natural Atom-Generator: it assembles food from air, water and light.

## Inside a seed

Numbers refer to the picture above.

- **1 — Seed coat.** Protects the embryo; hairy in tomatoes. Water enters
  through a tiny opening, the micropyle.
- **2 — Endosperm.** Stored food: starch, proteins, oils — the embryo lives
  on it until it has leaves.
- **3 — Cotyledons.** The first leaves, folded inside; the tomato embryo is
  coiled into a spiral.
- **4 — Radicle.** The first root, the first part to come out.
- **5 — DNA** in every cell: the growth program. There is no blueprint of
  the adult plant, only rules the cells repeat.

A tomato seed is 3–4 mm and about 3 mg. Life inside a dry seed is paused
until it takes up water and gets warm.

## How a plant builds itself from air and water

![Water, minerals, air and light in a plant](img/plant-flow.svg)

- **1 — Light** provides the energy.
- **2 — Air.** CO₂ enters the leaf through stomata, O₂ leaves.
- **3 — Water** rises from the roots through the xylem; most of it
  evaporates from the leaves and pulls new water up.
- **4 — Minerals** travel dissolved as ions: nitrogen (NO₃⁻, NH₄⁺),
  phosphorus (H₂PO₄⁻), potassium (K⁺), calcium (Ca²⁺), magnesium (Mg²⁺),
  sulfur (SO₄²⁻) and trace elements (Fe, Mn, Zn, Cu, B, Mo).
- **5 — Sugar** made in the leaves flows through the phloem to roots and
  fruit.

Photosynthesis: 6 CO₂ + 6 H₂O + light → C₆H₁₂O₆ + 6 O₂.

**The key point for Atom-Generator:** a plant's dry mass comes almost
entirely from air and water — carbon from CO₂, hydrogen and oxygen from
water; minerals are only a few percent. In the 1640s van Helmont grew a
willow in a pot for five years: the tree gained about 74 kg, the soil lost
about 57 g.

## Fractals: plants repeat their own rules

![One growth rule after 1–4 steps, and sunflower spirals](img/fractal-plants.svg)

- **L-systems.** In 1968 Aristid Lindenmayer described growth as a rewriting
  rule — "a stem becomes a stem with branches" — applied again and again.
  Pictures 1–4 show the same rule after 1, 2, 3 and 4 steps. Prusinkiewicz
  and Lindenmayer's book "The Algorithmic Beauty of Plants" (1990) is free
  online.
- **Sunflower spirals.** Each new primordium appears about 137.5° (the golden
  angle) from the previous one, and the spirals come in Fibonacci numbers.
  Douady and Couder (1992) showed the spirals arise by themselves from a
  simple rule — a new primordium forms where there is most room — and even
  reproduced them with drops of magnetic fluid. In the plant, the hormone
  auxin carries out this rule.
- **Romanesco.** Azpeitia et al. (Science, 2021): the fractal form appears
  when buds start to become flowers, fail, and turn into new stems — stems
  upon stems.
- **Veins as a fractal network.** West, Brown and Enquist (Nature, 1999): a
  space-filling branching vascular network predicts how a plant's size, mass
  and metabolism are related.
- **The limit.** A plant is fractal-like over only a few levels (trunk →
  branch → twig → leaf), not forever. The "algorithm" is written in genes and
  hormones, and light, wind and neighbours change it. The seed stores rules;
  the shape grows from repeating them.

## The whole tomato journey: from seed to seeds

![Tomato cycle: seed, sprout, seedling, plant, flower, fruit, seeds](img/tomato-cycle.svg)

Times are rough: variety and conditions change them.

1. **Imbibition.** The seed takes up water; cells wake up.
2. **Germination — 5–10 days** at 21–27 °C. The radicle comes out, a stem
   loop lifts the cotyledons to the light.
3. **Seedling — 2–3 weeks.** True leaves appear.
4. **Growth — 3–6 weeks.** The stem branches; leaves work as solar panels.
5. **Flowering.** Tomato flowers pollinate themselves, but the pollen must be
   shaken loose — by a bumblebee outdoors, by gentle tapping or a vibrator
   indoors.
6. **Fruit growth — several weeks.** Cells divide, then take up water: a ripe
   tomato is more than 90 % water.
7. **Ripening.** Chlorophyll breaks down, red lycopene builds up, and the gas
   hormone ethylene drives ripening. Inside are new seeds in gel — the circle
   closes.

From sowing to the first ripe fruit usually takes 90–120 days.

## Where to start

- [ ] Grow a tomato from seed in hydroponics (NFT or a Kratky jar) and keep
      `#growth-log`: date, photo, pH, EC, temperature.
- [ ] Look inside a seed: soak a bean overnight and cut it — coat,
      cotyledons and radicle are visible. A loupe or USB microscope helps.
- [ ] Sensors with the Automation server: pH, EC, solution temperature,
      humidity, light — logged every 10 minutes.
- [ ] Write an L-system (Rust or Python) and compare it with photos of the
      plant: branching angles, branches per level.
- [ ] Check "where the mass comes from": weigh dry seeds and the dried plant,
      and how much salt left the solution.
- [ ] Make a first artificial seed: an alginate bead with a bud (below).

## Artificial seeds already exist

A synthetic seed is an embryo or a bud grown in a sterile vessel and packed
in gel. Sodium alginate (from brown seaweed) is dripped into calcium chloride
solution and the drops harden into beads; nutrients added to the gel act as an
"artificial endosperm". The first ones were made in the 1980s (alfalfa,
celery, cauliflower). They are used for plants without seeds, rare varieties
and storage.

**Not possible yet:** assembling a living seed from molecules. It takes a
living cell with DNA; today "generating a seed" means multiplying living cells
and packing them.

## A seed machine concept

![A synthetic seed line](img/seed-machine.svg)

1. **Input:** a piece of a plant (leaf or bud), surface-sterilised.
2. **Sterile bioreactor** with nutrient medium and hormones: cells divide and
   form embryos; a camera counts them and picks healthy ones.
3. **Dropper:** embryo in alginate → drop → calcium chloride → bead.
4. **Bead seeds:** rinsed, kept cold for a few weeks.
5. **Germination** in the machine's hydroponics — and the tomato journey
   starts again.

**Logic:** a camera and recognition sort embryos; a controller (Rust on an
Orange Pi) keeps temperature, light and sterility; each seed gets a log. For
Atom-Generator this is one more chamber: input — mineral solution, CO₂ and
light; assembler — the plant; output — food and seeds.

## Server channels

- `#seed-inside` — seed anatomy, sections, microscope photos.
- `#fractal-plants` — L-systems, spirals, growth models.
- `#growth-log` — growing diaries with dates and measurements.
- `#artificial-seeds` — tissue culture, alginate seeds.
- `#seed-machine` — the machine's design and prototype.

## Reading

- [3D: a tomato's journey, L-systems, sunflower, seed machine (in Russian)](web/seed-generator.html)
- [Prusinkiewicz, Lindenmayer — The Algorithmic Beauty of Plants (free)](https://algorithmicbotany.org/papers/#abop)
- [Douady, Couder 1992 — phyllotaxis as self-organisation](https://doi.org/10.1103/PhysRevLett.68.2098)
- [Azpeitia et al. 2021, Science — cauliflower fractals](https://doi.org/10.1126/science.abg5999)
- [West, Brown, Enquist 1999, Nature — plant vascular systems](https://doi.org/10.1038/23251)
- [Redenbaugh et al. 1986 — the first artificial seeds](https://doi.org/10.1038/nbt0986-797)
- [L-system](https://en.wikipedia.org/wiki/L-system)

---

*The map is not the territory: this is a starting plan — check it and extend it.*
