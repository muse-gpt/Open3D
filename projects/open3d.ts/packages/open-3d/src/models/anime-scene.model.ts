import type { Command, Trs, Vec3 as V3 } from '../document.js';
import { defineModel, type ModelContext } from '../model.js';

interface SceneBox {
    readonly name: string;
    readonly size: V3;
    readonly at: V3;
    readonly color: string;
}

/** Builds one replaceable scene asset from coloured boxes with namespaced names. */
function buildScene(m: ModelContext, boxes: readonly SceneBox[]): void {
    const geometry: Command[] = [];
    boxes.forEach((box, index) => {
        geometry.push({ kind: 'add-boxy', name: box.name, size: box.size });
        const transform: Trs = { translation: box.at };
        geometry.push({ kind: 'place', name: box.name, definition: index, transform });
    });
    m.edit(geometry);
    const materials = m.edit(boxes.map((box) => ({ kind: 'add-material' as const, name: `${box.name}-color`, color: box.color }))).results;
    const assignments: Command[] = boxes.map((_, index) => ({
        kind: 'assign-material',
        definition: index,
        by: { kind: 'bounds', min: [-4000, -4000, -4000], max: [4000, 4000, 4000] },
        slot: (materials[index] as { slot: number }).slot,
    }));
    m.edit(assignments);
}

/** Neutral review studio: flat floor and a pale backdrop. */
export const AnimeStudioScene = defineModel({
    key: 'scene/anime-studio',
    slot: 'anime-scene',
    revision: '1',
    build(m) {
        buildScene(m, [
            { name: 'floor', size: [4200, 40, 4200], at: [0, -1440, 0], color: '#a6a9b0' },
            { name: 'backdrop', size: [4200, 2200, 30], at: [0, -300, -1500], color: '#c9ccd2' },
        ]);
    },
});

/** Original grass and rock valley backdrop. */
export const AnimeValleyScene = defineModel({
    key: 'scene/anime-valley',
    slot: 'anime-scene',
    revision: '1',
    build(m) {
        buildScene(m, [
            { name: 'ground', size: [4200, 40, 4200], at: [0, -1440, 0], color: '#4a6b3d' },
            { name: 'sky', size: [4200, 2200, 30], at: [0, -300, -1700], color: '#b9d6ef' },
            { name: 'waterfall', size: [220, 1500, 24], at: [260, -720, -1500], color: '#9fc7e8' },
            { name: 'rock.a', size: [420, 320, 360], at: [-780, -1280, -260], color: '#6b6f63' },
            { name: 'rock.b', size: [560, 220, 300], at: [820, -1340, -420], color: '#73776b' },
            { name: 'rock.c', size: [260, 140, 240], at: [-420, -1380, 460], color: '#62665a' },
            { name: 'bush.a', size: [220, 160, 180], at: [520, -1370, 320], color: '#5d8a4a' },
            { name: 'bush.b', size: [180, 130, 150], at: [-620, -1390, 220], color: '#527d41' },
        ]);
    },
});
