import { defineConfig } from '@vmz/vmz';

/**
 * Read-only viewer: a separate static VMZ build served to its own window. It
 * shares the JSON protocol and the native renderer with the editor, but not the
 * editor page, its component catalog or its editing history.
 */
export default defineConfig({
    delivery: {
        default: 'static',
        profiles: {
            static: {
                host: 'browser',
                assembly: 'web-static',
            },
        },
    },
});
