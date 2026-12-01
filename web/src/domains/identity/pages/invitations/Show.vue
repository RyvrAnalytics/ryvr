<script setup lang="ts">
import { Head, Link, router } from '@inertiajs/vue3';
import { login, logout, register } from '@/shared/routes';

defineProps<{
    workspace: string;
    email: string;
    role: string;
    inviter: string;
    signedInAs: string | null;
}>();

defineOptions({ layout: { title: 'You are invited', description: '' } });
</script>

<template>
    <Head title="Invitation" />
    <div class="space-y-5 text-sm">
        <p>
            <strong>{{ inviter }}</strong> invited you to
            <strong>{{ workspace }}</strong> as
            {{ /^[aeo]/.test(role) ? 'an' : 'a' }} {{ role }}. The invitation
            was sent to <strong>{{ email }}</strong
            >.
        </p>
        <template v-if="signedInAs">
            <p class="text-muted-foreground">
                You are signed in as {{ signedInAs }}. To use the invitation,
                sign out and open the link again.
            </p>
            <button
                type="button"
                class="btn-primary w-full"
                @click="router.post(logout().url)"
            >
                Sign out
            </button>
        </template>
        <template v-else>
            <Link :href="register()" class="btn-primary w-full"
                >Create an account</Link
            >
            <p class="text-center text-muted-foreground">
                Already have an account?
                <Link
                    :href="login()"
                    class="text-foreground underline underline-offset-4"
                    >Sign in</Link
                >
            </p>
        </template>
    </div>
</template>
