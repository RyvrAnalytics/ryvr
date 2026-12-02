import type { Directive } from 'vue';
import type { Auth } from '@/domains/identity/types';

type Workspace = {
    name: string;
    timezone: string;
    role: string;
    can: Record<string, boolean>;
};

// Extend ImportMeta interface for Vite...
declare module 'vite/client' {
    interface ImportMetaEnv {
        readonly VITE_APP_NAME: string;
        [key: string]: string | boolean | undefined;
    }

    interface ImportMeta {
        readonly env: ImportMetaEnv;
        readonly glob: <T>(pattern: string) => Record<string, () => Promise<T>>;
    }
}

declare module '@inertiajs/core' {
    export interface InertiaConfig {
        sharedPageProps: {
            name: string;
            locale: string;
            strings: Record<string, string>;
            auth: Auth;
            workspace: Workspace | null;
            rail: { id: string; name: string; domain: string; live: number }[];
            once: {
                newToken?: string;
                invitationLink?: string;
                newEmbedKey?: { id: string; secret: string };
                newIngestKey?: string;
            };
            [key: string]: unknown;
        };
    }
}

declare module 'vue' {
    interface GlobalDirectives {
        vFocus: Directive<HTMLElement, boolean | undefined>;
    }

    interface ComponentCustomProperties {
        t: typeof import('@/shared/i18n').t;
        plural: typeof import('@/shared/i18n').plural;
        $inertia: typeof Router;
        $page: Page;
        $headManager: ReturnType<typeof createHeadManager>;
    }
}
