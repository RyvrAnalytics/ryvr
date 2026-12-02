import { t } from '@/shared/i18n';

/** The name of a role in the active language. */
export function roleLabel(role: string): string {
    switch (role) {
        case 'owner':
            return t('Owner');
        case 'admin':
            return t('Admin');
        case 'analyst':
            return t('Analyst');
        case 'viewer':
            return t('Viewer');
        default:
            return role;
    }
}
