# Winged character blockout

C0/C1 proportion study with 47 editable parts. Default body scale: 1650 mm.
+Y is up, +Z is forward, +X is the character left. The official reference
guides the silhouette; auxiliary views inform proportions. Hidden wing and
tail roots are estimates. References stay outside the example.

The trunk is lofted from three eight-corner sections per part, so the chest
widens at the shoulders and the pelvis narrows into the waist. Each horn is one
swept octagon that tapers to a point, and each wing membrane is an open loft
with a real boundary, never a capped tube. Limbs, the tail links, the neck, the
cranium, the jaw and the feet are two-ring or three-ring tubes, so no part of
the blockout is a box any more. Each eye and each eyelid is a flat octagonal
plate turned to the face normal, so a plate hugs the curve instead of floating
beside the silhouette.

On Windows x64 with Node 24, pnpm 10 and the Rust build prerequisites, start
at the repository root:

    pnpm install --frozen-lockfile
    pnpm run build
    Set-Location projects/open3d.ts/examples/05-character
    pnpm install --ignore-workspace --lockfile=false
    pnpm run check

The example uses the SDK package root and needs no resolver or native override.
The check writes out/character-blockout.json and seven review views (front, side,
back, both three-quarters, a low angle and a wing-root close-up), and it verifies
save/reopen, feet on the ground, adjustable wing span, independent chest and
pelvis offsets, a wider chest ring that leaves every other part's world bounds
untouched, and that the trunk and horns close while the membrane keeps its
boundary. buildBlockout accepts heightMm, wingReach, chestOffsetMm,
pelvisOffsetMm and chestSection. These parameters rebuild the model.

`buildBlockout` also returns one bone per declared link, and the check poses that
skeleton: every bone keeps its declared length, a turn of the hand leaves its own
head alone, each weighted sample vertex lands exactly where a rotation about that
bone puts it, and a two-bone solve reaches a target inside the arm's span without
stretching either bone. The four orthogonal views are also rendered once more with
the bones drawn through the body, so a bone that leaves its part is visible at a
glance.

Every part is then bound to the one bone that carries it (`boneFor` names that
mapping), and the right arm is raised in a review picture. Weights live in the
document, the pose lives in the render call, and the rest pose is one call away.
A weight map for the spine is drawn from the same binding: white where the spine
carries the part, red everywhere another bone does. The document itself holds no
pose: a pose is a render argument, while an action clip is data the document
keeps.

The mouth is a shape key rather than a bone: `openJaw` turns every jaw vertex
about one transverse hinge in front of the ear line (`jawHinge`), so the chin
drops thirty millimetres and comes back while the hinge line keeps its height.
The check measures that drop on world bounds at weight 1, 0.4 and 0, proves the
cage comes back exactly when the weight is zero, and confirms no other part
moves. Three head close-ups at one camera show the sweep: rest, forty percent and
the whole turn, each in clay and in wire.

The eyelid is the second shape key: each lid is its own part on the head bone, so
a blink keys only that lid and the eye beneath it must hold still. The key drops
each lid thirty-six millimetres, which the check measures on world bounds while
the eye and the cranium keep theirs, and two close-ups show the open and closed
states in clay and in wire.

The key also leaves the document: `out/character-blockout.glb` carries every
visible placement as a node, the jaw as a glTF morph target at weight one and the
two lids as targets at weight zero over a neutral cage, the whole rig as one skin
— thirty-two joint nodes with their rest transforms, inverse bind matrices and
per-corner `JOINTS_0`/`WEIGHTS_0` — the wave as one rotation channel per keyed
joint and a hop as a placement translation channel, baked once per frame so the
easing needs no curve evaluator, and a sixty-four pixel clay shot baked into the
file as the base-colour map. A consumer can play both clips, open the mouth,
close the lids and read the texture without the editor's state.

The clips are stored in the document before the export, so the file is written by
name rather than from keys passed beside it. The same stored wave is also a
picture source: a render may name a clip and a project frame, the frame goes
through the clip's window, and the resulting picture is byte-identical to the one
an explicit pose produced at that frame.

The wave is a clip, not a pose: `sampleClip` takes the same skeleton plus keyed
turns on the right upper arm, the right forearm and the spine, and answers the
rotations at one frame, which the check feeds straight into a render. Frame zero
and frame twenty-four are the rest pose, the raised hand is well above the rest
hand, frame three sits between them, the swinging forearm moves the hand more
than a hundred millimetres and frame eighteen puts it back exactly where it
started. Four frames of the wave are drawn at the front camera, the raised one
also in wire, and the document keeps its revision because a sample is never an
edit.
