<script setup lang="ts">
import { translatable } from '@/shared/i18n';
import { Form, Head } from '@inertiajs/vue3';
import InputError from '@/shared/components/InputError.vue';
import PasswordInput from '@/domains/identity/components/PasswordInput.vue';
import TextLink from '@/shared/components/TextLink.vue';
import { Button } from '@/shared/components/ui/button';
import { Input } from '@/shared/components/ui/input';
import { Label } from '@/shared/components/ui/label';
import { Spinner } from '@/shared/components/ui/spinner';
import { login } from '@/shared/routes';
import { registerForm as registerFormRoutes } from '@/shared/routes';

const store = registerFormRoutes.store;

defineProps<{
    passwordRules: string;
    registrationOpen: boolean;
    invitedEmail?: string | null;
}>();

defineOptions({
    layout: {
        title: translatable('Create an account'),
        description: translatable(
            'Enter your details below to create your account',
        ),
    },
});
</script>

<template>
    <Head :title="t('Register')" />

    <div v-if="!registrationOpen" class="space-y-4 text-center text-sm">
        <p>{{ t('Sign-ups are closed on this instance.') }}</p>
        <p class="text-muted-foreground">
            {{
                t(
                    'Ask an admin to invite you, then open the link from your invitation.',
                )
            }}
        </p>
        <TextLink :href="login()">{{ t('Sign in instead') }}</TextLink>
    </div>

    <Form
        v-else
        v-bind="store.form()"
        :reset-on-success="['password', 'password_confirmation']"
        v-slot="{ errors, processing }"
        class="flex flex-col gap-6"
    >
        <div class="grid gap-6">
            <div class="grid gap-2">
                <Label for="name">{{ t('Name') }}</Label>
                <Input
                    id="name"
                    type="text"
                    required
                    v-focus
                    :tabindex="1"
                    autocomplete="name"
                    name="name"
                    :placeholder="t('Full name')"
                />
                <InputError :message="errors.name" />
            </div>

            <div class="grid gap-2">
                <Label for="email">{{ t('Email address') }}</Label>
                <Input
                    id="email"
                    type="email"
                    required
                    :tabindex="2"
                    autocomplete="email"
                    name="email"
                    :default-value="invitedEmail ?? undefined"
                    placeholder="email@example.com"
                />
                <InputError :message="errors.email" />
            </div>

            <div class="grid gap-2">
                <Label for="password">{{ t('Password') }}</Label>
                <PasswordInput
                    id="password"
                    required
                    :tabindex="3"
                    autocomplete="new-password"
                    name="password"
                    :placeholder="t('Password')"
                    :passwordrules="passwordRules"
                />
                <InputError :message="errors.password" />
            </div>

            <div class="grid gap-2">
                <Label for="password_confirmation">{{
                    t('Confirm password')
                }}</Label>
                <PasswordInput
                    id="password_confirmation"
                    required
                    :tabindex="4"
                    autocomplete="new-password"
                    name="password_confirmation"
                    :placeholder="t('Confirm password')"
                    :passwordrules="passwordRules"
                />
                <InputError :message="errors.password_confirmation" />
            </div>

            <Button
                type="submit"
                class="mt-2 w-full"
                tabindex="5"
                :disabled="processing"
                data-test="register-user-button"
            >
                <Spinner v-if="processing" />
                {{ t('Create account') }}
            </Button>
        </div>

        <div class="text-center text-sm text-muted-foreground">
            {{ t('Already have an account?') }}
            <TextLink
                :href="login()"
                class="underline underline-offset-4"
                :tabindex="6"
                >{{ t('Log in') }}</TextLink
            >
        </div>
    </Form>
</template>
