<script setup lang="ts">
import Trans from '@/shared/components/Trans.vue';
</script>

<template>
    <div class="text-sm">
        <p class="text-muted-foreground">
            {{
                t(
                    'These are always filtered out, on every site. Each one is counted on the dashboard so you can see what was removed.',
                )
            }}
        </p>
        <dl class="mt-4 grid gap-x-6 gap-y-3 sm:grid-cols-2">
            <div>
                <dt>{{ t('Monitoring probes') }}</dt>
                <dd class="text-muted-foreground">
                    {{
                        t(
                            'Uptime checks, Grafana and Prometheus blackbox probes, synthetic tests, health checks, link previews.',
                        )
                    }}
                </dd>
            </div>
            <div>
                <dt>{{ t('AI agents') }}</dt>
                <dd class="text-muted-foreground">
                    {{
                        t(
                            'Crawlers and browsing agents that fetch pages for AI models and assistants.',
                        )
                    }}
                </dd>
            </div>
            <div>
                <dt>{{ t('Automated browsers') }}</dt>
                <dd class="text-muted-foreground">
                    {{
                        t(
                            'Headless and remote-controlled browsers, test runners and HTTP libraries.',
                        )
                    }}
                </dd>
            </div>
            <div>
                <dt>{{ t('Crawlers and spam') }}</dt>
                <dd class="text-muted-foreground">
                    {{
                        t(
                            'Search and SEO crawlers, security scanners, known referrer spam, and hits from hostnames that are not this site.',
                        )
                    }}
                </dd>
            </div>
        </dl>
        <p class="mt-4 text-muted-foreground">
            <Trans
                :text="
                    t(
                        'To stop counting your own visits on one browser, open any page of your site with :on added to the address. Use :off to undo it.',
                    )
                "
            >
                <template #on
                    ><code class="rounded bg-muted px-1"
                        >?ryvr_ignore=1</code
                    ></template
                >
                <template #off
                    ><code class="rounded bg-muted px-1"
                        >?ryvr_ignore=0</code
                    ></template
                >
            </Trans>
        </p>
    </div>
</template>
