import { t } from '@/shared/i18n';

/** The name of a site's environment in the active language. */
export function environmentLabel(environment: string): string {
    switch (environment) {
        case 'production':
            return t('Production');
        case 'staging':
            return t('Staging');
        case 'development':
            return t('Development');
        default:
            return environment;
    }
}
