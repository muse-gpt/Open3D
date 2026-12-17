# Winged character blockout

C0/C1 proportion study with 53 editable parts. Default body scale: 1650 mm.
+Y is up, +Z is forward, +X is the character left. The official reference
guides the silhouette; auxiliary views inform proportions. Hidden wing and
tail roots are estimates. References stay outside the example.

The trunk is lofted from three eight-corner sections per part, so the chest
widens at the shoulders and the pelvis narrows into the waist. Each horn is one
swept octagon that tapers to a point, and each wing membrane is an open loft
with a real boundary, never a capped tube. Limbs, sleeves, wing segments, wing
cuffs, tail links, the neck, cranium, jaw and feet are three-ring tubes with a
soft mid swell; a long hair sheet hangs behind the shoulders, a flared skirt
covers the thighs, and each eye is a closed spheroid while each eyelid is a
thick octagonal plate turned to the face normal.

On Windows x64 with Node 24, pnpm 10 and the Rust build prerequisites, start at
the repository root:

    pnpm install --frozen-lockfile
    pnpm run build
    Set-Location projects/open3d.ts/examples/05-character
    pnpm install --ignore-workspace --lockfile=false
    pnpm run check

The example uses the SDK package root and needs no resolver or native override.
The check writes `out/character-blockout.json`, seven review views (front, side,
back, both three-quarters, a low angle and a wing-root close-up) in clay and
wire, and verifies save/reopen, feet on the ground, adjustable wing span,
independent chest and pelvis offsets, a wider chest ring that leaves every
other part's world bounds untouched, and that the trunk and horns close while
the membrane keeps its boundary. `buildBlockout` accepts `heightMm`,
`wingReach`, `chestOffsetMm`, `pelvisOffsetMm` and `chestSection`. It also
returns a `toWorld(part, local)` helper so weight painting works in world
millimetres.

`buildBlockout` returns one bone per declared link (31 joints). The check poses
that skeleton: every bone keeps its declared length, a turn of the hand leaves
its own head alone, each weighted sample vertex lands where a rotation about
that bone puts it, and a two-bone solve reaches a target inside the arm span
without stretching either bone. The four orthogonal views are also rendered
with the bones drawn through the body.

The parts are then bound with blended weights: limbs, sleeves, the wing
membrane, wing rays, wing cuffs and the tail chain carry two-bone hat weights
along their chain, so a joint bends one continuous surface, while the remaining
parts stay rigid to the one bone `boneFor` names. The check asserts every
vertex sums to one, reports how many vertices blend two bones, and uses the
shared `evaluate` entry to prove that raising the right arm leaves every wing
and tail vertex bit-identical, turning the spine leaves the tail root, legs
and skirt bit-identical while the head follows, and folding the left wing moves
the left membrane without touching the right side. A weight map for the spine
is rendered from the same binding.

The mouth is a shape key rather than a bone: `openJaw` turns every jaw vertex
about one transverse hinge in front of the ear line (`jawHinge`), so the chin
drops thirty millimetres while the hinge line keeps its height; `smileOffsets`
lifts and widens the two upper mouth corners as a second key on the same jaw.
The check measures the open drop at weight 1, 0.4 and 0, verifies that open and
smile compose, and proves weight zero restores the cage exactly without moving
any other part.

Each eyelid is its own part on the head bone with its own blink key: each lid
drops thirty-six millimetres, the eye below stays still, the cranium keeps its
bounds, and closing only the left lid leaves the right lid and both eyes
untouched. Head close-ups show rest, half open, fully open, smile, open-eyed and
closed-eyed states in clay and wire.

The complete revision is saved to `out/character-blockout.json` and reopened;
every review picture and the exported file below come from that reopened copy.
The wave is stored in the document: frame six through `render({ clip })` is
byte-identical to the explicit pose produced at that frame on the same
reopened revision, and `evaluate({ clip })` reports all 31 joint world
transforms, the effective morph weights and the deformed world vertices of all
53 placements.

`out/character-blockout.glb` carries every visible placement as a skinned node
without a local transform (the placement transform is folded into each skin's
inverse bind matrices), 53 skins over 31 joint nodes, the jaw as two morph
targets at authored weights `[1, 0]` (jaw open, smile closed) and both lids as
targets at weight `0` over a neutral cage, the wave as one rotation channel per
keyed joint, the hop as a spine translation channel, and a baked clay shot as
the base-colour map assigned only to the unwrapped head material slot. The
character file passes the Khronos glTF Validator with zero errors, warnings,
infos and hints.
