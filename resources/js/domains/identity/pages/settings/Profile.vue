<script setup lang="ts">
import { Form, Head, usePage } from '@inertiajs/vue3';
import {} from '@inertiajs/vue3';
import { computed, ref } from 'vue';
import { profile as ProfileController } from '@/shared/routes';
import DeleteUser from '@/domains/identity/components/DeleteUser.vue';
import Heading from '@/shared/components/Heading.vue';
import InputError from '@/shared/components/InputError.vue';
import { Button } from '@/shared/components/ui/button';
import { Input } from '@/shared/components/ui/input';
import { Label } from '@/shared/components/ui/label';
import { profile as profileRoutes } from '@/shared/routes';

defineOptions({
    layout: {
        breadcrumbs: [
            {
                title: 'Profile settings',
                href: profileRoutes.edit(),
            },
        ],
    },
});

const page = usePage();
const user = computed(() => page.props.auth.user);
const moved = ref(false);
</script>

<template>
    <Head title="Profile settings" />

    <h1 class="sr-only">Profile settings</h1>

    <div class="flex flex-col space-y-6">
        <Heading
            variant="small"
            title="Profile"
            description="Update your name and email address"
        />

        <Form
            v-bind="ProfileController.update.form()"
            class="space-y-6"
            v-slot="{ errors, processing }"
        >
            <div class="grid gap-2">
                <Label for="name">Name</Label>
                <Input
                    id="name"
                    class="mt-1 block w-full"
                    name="name"
                    :default-value="user.name"
                    required
                    autocomplete="name"
                    placeholder="Full name"
                />
                <InputError class="mt-2" :message="errors.name" />
            </div>

            <div class="grid gap-2">
                <Label for="email">Email address</Label>
                <Input
                    id="email"
                    type="email"
                    class="mt-1 block w-full"
                    name="email"
                    :default-value="user.email"
                    required
                    autocomplete="username"
                    placeholder="Email address"
                    @input="
                        moved =
                            ($event.target as HTMLInputElement).value.trim() !==
                            user.email
                    "
                />
                <InputError class="mt-2" :message="errors.email" />
            </div>

            <div v-if="moved" class="grid gap-2">
                <Label for="current_password">Current password</Label>
                <Input
                    id="current_password"
                    type="password"
                    class="mt-1 block w-full"
                    name="current_password"
                    required
                    autocomplete="current-password"
                />
                <p class="text-sm text-muted-foreground">
                    Needed to change your email address.
                </p>
                <InputError class="mt-2" :message="errors.current_password" />
            </div>

            <div class="flex items-center gap-4">
                <Button :disabled="processing" data-test="update-profile-button"
                    >Save</Button
                >
            </div>
        </Form>
    </div>

    <DeleteUser />
</template>
