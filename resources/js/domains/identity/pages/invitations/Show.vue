<script setup lang="ts">
import { Head, Link, router } from '@inertiajs/vue3';
import { login, logout, register } from '@/shared/routes';
import { roleLabel } from '@/domains/identity/roles';
import Trans from '@/shared/components/Trans.vue';
import { translatable } from '@/shared/i18n';

defineProps<{
    workspace: string;
    email: string;
    role: string;
    inviter: string;
    signedInAs: string | null;
}>();

defineOptions({
    layout: { title: translatable('You are invited'), description: '' },
});
</script>

<template>
    <Head :title="t('Invitation')" />
    <div class="space-y-5 text-sm">
        <p>
            <Trans
                :text="
                    t(
                        ':inviter invited you to :workspace with the role :role. The invitation was sent to :email.',
                    )
                "
            >
                <template #inviter
                    ><strong>{{ inviter }}</strong></template
                >
                <template #workspace
                    ><strong>{{ workspace }}</strong></template
                >
                <template #role>{{ roleLabel(role) }}</template>
                <template #email
                    ><strong>{{ email }}</strong></template
                >
            </Trans>
        </p>
        <template v-if="signedInAs">
            <p class="text-muted-foreground">
                {{
                    t(
                        'You are signed in as :email. To use the invitation, sign out and open the link again.',
                        { email: signedInAs },
                    )
                }}
            </p>
            <button
                type="button"
                class="btn-primary w-full"
                @click="router.post(logout().url)"
            >
                {{ t('Sign out') }}
            </button>
        </template>
        <template v-else>
            <Link :href="register()" class="btn-primary w-full">{{
                t('Create an account')
            }}</Link>
            <p class="text-center text-muted-foreground">
                {{ t('Already have an account?') }}
                <Link
                    :href="login()"
                    class="text-foreground underline underline-offset-4"
                    >{{ t('Sign in') }}</Link
                >
            </p>
        </template>
    </div>
</template>
