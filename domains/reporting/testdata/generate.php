<?php

// Regenerates php.json: php generate.php <ryvr-php path> > php.json
// Set CLICKHOUSE_* to the database the Go test seeds (ryvr_go_analytics_test).
require $argv[1].'/vendor/autoload.php';
$app = require $argv[1].'/bootstrap/app.php';
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
config(['cache.default' => 'array']);

use App\Analytics\Analytics;
use App\Analytics\ClickHouse\ClickHouse;
use App\Analytics\Currents;
use App\Analytics\Query;
use App\Models\Goal;

$analytics = new Analytics(new ClickHouse([
    'url' => getenv('CLICKHOUSE_URL'), 'database' => getenv('CLICKHOUSE_DATABASE'),
    'username' => getenv('CLICKHOUSE_USERNAME'), 'password' => getenv('CLICKHOUSE_PASSWORD'),
]));
$one = '01960000-0000-7000-8000-000000000001';
$two = '01960000-0000-7000-8000-000000000002';
$cases = [
    ['sites' => [$one], 'zone' => 'UTC', 'from' => '2026-03-31', 'to' => '2026-04-29', 'filters' => []],
    ['sites' => [$one, $two], 'zone' => 'America/Edmonton', 'from' => '2026-03-31', 'to' => '2026-04-29', 'filters' => []],
    ['sites' => [$one], 'zone' => 'America/Edmonton', 'from' => '2026-03-08', 'to' => '2026-03-08', 'filters' => []],
    ['sites' => [$one], 'zone' => 'Asia/Kolkata', 'from' => '2026-04-10', 'to' => '2026-04-11', 'filters' => ['country' => 'CA']],
    ['sites' => [$two], 'zone' => 'UTC', 'from' => '2025-11-01', 'to' => '2026-04-29', 'filters' => ['browser' => '!Chrome']],
    ['sites' => [$one], 'zone' => 'UTC', 'from' => '2026-03-31', 'to' => '2026-04-29', 'filters' => ['page' => '/blog/*', 'device' => 'mobile']],
    ['sites' => [$one], 'zone' => 'UTC', 'from' => '2026-03-31', 'to' => '2026-04-29', 'filters' => ['page' => '!/blog/100%*']],
    ['sites' => [$one], 'zone' => 'UTC', 'from' => '2020-01-01', 'to' => '2020-01-31', 'filters' => []],
];
$goals = [];
foreach ([['pageview', '/blog/*'], ['event', 'Signup'], ['pageview', '/pricing']] as $i => [$type, $value]) {
    $goal = new Goal(['name' => "g{$i}", 'type' => $type, 'value' => $value]);
    $goal->forceFill(['id' => "g{$i}", 'project_id' => $one]);
    $goals[] = $goal;
}
$out = [];
foreach ($cases as $case) {
    $q = Query::forPeriod($case['sites'], 'custom', $case['zone'], $case['filters'], $case['from'], $case['to']);
    $drops = $analytics->drops($q);
    ksort($drops);
    $breakdowns = [];
    foreach (['page', 'channel', 'referrer', 'country', 'city', 'event', 'utm_campaign', 'browser', 'entry_page', 'exit_page'] as $d) {
        $breakdowns[$d] = $analytics->breakdown($q, $d, 20);
    }
    $per = [];
    foreach ($analytics->perProject($q) as $id => $row) {
        $per[$id] = $row;
    }
    $out[] = $case + [
        'interval' => $q->interval(), 'buckets' => $q->buckets(), 'from_date' => $q->from->toDateString(),
        'summary' => $analytics->summary($q), 'previous' => $analytics->summary($q->previous()),
        'series' => $analytics->timeseries($q), 'channels' => array_map(fn ($c) => ['name' => $c['name'], 'visits' => array_sum($c['visits'])], $analytics->channelSeries($q)),
        'breakdowns' => $breakdowns, 'batched' => $analytics->breakdowns($q, ['page', 'event', 'utm_campaign', 'channel'], 20),
        'per_site' => $per, 'drops' => (object) $drops, 'goals' => $analytics->goals($q, $goals),
        'flow_total' => array_sum(array_column($analytics->flows($q)['links'], 'visits')),
        'flow_sources' => $analytics->flows($q)['nodes']['sources'],
        'keys' => $analytics->propertyKeys($q, 'Signup'), 'plan' => $analytics->propertyBreakdown($q, 'Signup', 'plan'),
        'changes' => (new Currents($analytics))->forQuery($q),
    ];
}
echo json_encode($out, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR), "\n";
