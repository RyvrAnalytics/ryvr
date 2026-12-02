<script setup lang="ts">
import { Form, Head, usePage } from '@inertiajs/vue3';
import { computed, ref } from 'vue';
import { profile as ProfileController } from '@/shared/routes';
import DeleteUser from '@/domains/identity/components/DeleteUser.vue';
import Heading from '@/shared/components/Heading.vue';
import InputError from '@/shared/components/InputError.vue';
import { Button } from '@/shared/components/ui/button';
import { Input } from '@/shared/components/ui/input';
import { Label } from '@/shared/components/ui/label';

defineProps<{ locales: string[] }>();

const page = usePage();

/** Each language is named in itself, so people find their own. */
function languageName(code: string): string {
    try {
        const name =
            new Intl.DisplayNames([code], { type: 'language' }).of(code) ??
            code;
        return name.charAt(0).toLocaleUpperCase(code) + name.slice(1);
    } catch {
        return code;
    }
}
const user = computed(() => page.props.auth.user);
const moved = ref(false);
</script>

<template>
    <Head :title="t('Profile settings')" />

    <h1 class="sr-only">{{ t('Profile settings') }}</h1>

    <div class="flex flex-col space-y-6">
        <Heading
            variant="small"
            :title="t('Profile')"
            :description="t('Update your name and email address')"
        />

        <Form
            v-bind="ProfileController.update.form()"
            class="space-y-6"
            v-slot="{ errors, processing }"
        >
            <div class="grid gap-2">
                <Label for="name">{{ t('Name') }}</Label>
                <Input
                    id="name"
                    class="mt-1 block w-full"
                    name="name"
                    :default-value="user.name"
                    required
                    autocomplete="name"
                    :placeholder="t('Full name')"
                />
                <InputError class="mt-2" :message="errors.name" />
            </div>

            <div class="grid gap-2">
                <Label for="email">{{ t('Email address') }}</Label>
                <Input
                    id="email"
                    type="email"
                    class="mt-1 block w-full"
                    name="email"
                    :default-value="user.email"
                    required
                    autocomplete="username"
                    :placeholder="t('Email address')"
                    @input="
                        moved =
                            ($event.target as HTMLInputElement).value.trim() !==
                            user.email
                    "
                />
                <InputError class="mt-2" :message="errors.email" />
            </div>

            <div v-if="moved" class="grid gap-2">
                <Label for="current_password">{{
                    t('Current password')
                }}</Label>
                <Input
                    id="current_password"
                    type="password"
                    class="mt-1 block w-full"
                    name="current_password"
                    required
                    autocomplete="current-password"
                />
                <p class="text-sm text-muted-foreground">
                    {{ t('Needed to change your email address.') }}
                </p>
                <InputError class="mt-2" :message="errors.current_password" />
            </div>

            <div class="grid gap-2">
                <Label for="locale">{{ t('Language') }}</Label>
                <select
                    id="locale"
                    name="locale"
                    class="field-input mt-1"
                    :value="user.locale ?? ''"
                >
                    <option value="">{{ t('Same as my browser') }}</option>
                    <option v-for="code in locales" :key="code" :value="code">
                        {{ languageName(code) }}
                    </option>
                </select>
                <InputError class="mt-2" :message="errors.locale" />
            </div>

            <div class="flex items-center gap-4">
                <Button
                    :disabled="processing"
                    data-test="update-profile-button"
                    >{{ t('Save') }}</Button
                >
            </div>
        </Form>
    </div>

    <DeleteUser />
</template>
