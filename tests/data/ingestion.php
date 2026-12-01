<?php

// Regenerates php.json from ryvr-php: php generate.php <ryvr-php path> > php.json
require $argv[1].'/vendor/autoload.php';

use App\Ingestion\Enrichment\Salts;
use App\Ingestion\Enrichment\Source;
use App\Ingestion\Enrichment\UserAgent;
use App\Ingestion\Exclusion\BotDetector;
use App\Ingestion\Exclusion\Operator;
use App\Models\Project;

$agents = [
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.2903.51',
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 OPR/115.0.0.0',
    'Mozilla/5.0 (Windows NT 6.1; WOW64; Trident/7.0; rv:11.0) like Gecko',
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:132.0) Gecko/20100101 Firefox/132.0',
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15',
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:132.0) Gecko/20100101 Firefox/132.0',
    'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
    'Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1',
    'Mozilla/5.0 (iPhone; CPU iPhone OS 17_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/131.0.6778.73 Mobile/15E148 Safari/604.1',
    'Mozilla/5.0 (iPhone; CPU iPhone OS 17_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) FxiOS/132.0 Mobile/15E148 Safari/605.1.15',
    'Mozilla/5.0 (iPad; CPU OS 16_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6 Mobile/15E148 Safari/604.1',
    'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36',
    'Mozilla/5.0 (Linux; Android 14; SM-X710) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
    'Mozilla/5.0 (Linux; Android 13; SAMSUNG SM-S918B) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/26.0 Chrome/122.0.0.0 Mobile Safari/537.36',
    'Mozilla/5.0 (Linux; Android 10; HD1913) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36 EdgA/131.0.2903.48',
    'Mozilla/5.0 (Android 14; Mobile; rv:132.0) Gecko/132.0 Firefox/132.0',
    'Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
    'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
    'Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:132.0) Gecko/20100101 Firefox/132.0',
    'Mozilla/5.0 (X11; FreeBSD amd64; rv:120.0) Gecko/20100101 Firefox/120.0',
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 YaBrowser/24.10 Safari/537.36',
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Vivaldi/7.0',
    'Mozilla/5.0 (Linux; Android 11; KFTRWI) AppleWebKit/537.36 (KHTML, like Gecko) Silk/112.3.1 like Chrome/112.0.0.0 Safari/537.36',
    'Mozilla/5.0 (PlayStation 5 3.11) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/13.0 Safari/605.1.15',
    'Mozilla/5.0 (Nintendo Switch; WifiWebAuthApplet) AppleWebKit/609.4 (KHTML, like Gecko) NF/6.0.2.21.3 NintendoBrowser/5.1.0.22474',
    'Opera/9.80 (Windows NT 6.1; U; en) Presto/2.8.131 Version/11.11',
    'Mozilla/5.0 (Linux; U; Android 4.0.3; de-ch; HTC Sensation Build/IML74K) AppleWebKit/534.30 (KHTML, like Gecko) Version/4.0 Mobile Safari/534.30',
    'Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)',
    'Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; GPTBot/1.2; +https://openai.com/gptbot)',
    'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/131.0.0.0 Safari/537.36',
    'Blackbox Exporter/0.25.0', 'curl/8.9.1', 'python-requests/2.32', '', 'Mozilla/5.0', 'Some Reasonably Long Unknown Agent 1.0',
    'Mozilla/5.0+(compatible; UptimeRobot/2.0; http://www.uptimerobot.com/)',
];

$refs = ['', 'https://www.google.com/', 'https://google.co.uk/search', 'https://news.ycombinator.com/item?id=1', 'https://t.co/x', 'https://chatgpt.com/', 'https://kagi.com/search',
    'https://mail.google.com/mail', 'https://www.example.com/a', 'https://blog.example.com/', 'https://Other.Example.org:8443/p?q=1', 'android-app://com.google.android.gm/', 'not a url',
    'https://notgoogle.com/', 'https://uk.search.yahoo.com/', 'https://m.facebook.com/', 'https://perplexity.ai/', 'https://mastodon.social/@a', 'https://mygoogle.com/'];

$queries = [[], ['utm_source' => 'newsletter', 'utm_medium' => 'email'], ['ref' => 'producthunt'], ['gclid' => 'x'], ['utm_medium' => 'CPC', 'utm_source' => 'google'], ['utm_medium' => 'social'],
    ['utm_source' => 'chatgpt.com'], ['utm_medium' => 'organic'], ['utm_medium' => 'affiliate'], ['utm_medium' => 'referral'], ['utm_campaign' => ' Spring ', 'utm_term' => 'é'], ['utm_source' => 'x', 'utm_medium' => 'banner-top']];

$operators = [['equals', 'ABC', 'abc'], ['contains', '/Admin/x', 'admin'], ['contains', 'x', ''], ['starts_with', '/Admin', '/adm'], ['regex', '/wp-login.php', 'wp-(login|admin)'], ['regex', 'a', '('],
    ['regex', 'a~b', 'a~B'], ['cidr', '10.1.2.3', '10.0.0.0/8'], ['cidr', '11.1.2.3', '10.0.0.0/8'], ['cidr', '10.1.2.3', '10.1.2.3'], ['cidr', '2001:db8::1', '2001:db8::/32'], ['cidr', '', '10.0.0.0/8'], ['cidr', '10.1.2.3', 'junk']];

$out = ['agents' => [], 'sources' => [], 'operators' => [], 'hosts' => [], 'spam' => []];
foreach ($agents as $ua) {
    foreach ([0, 390, 1024, 1920] as $w) {
        $out['agents'][] = ['ua' => $ua, 'width' => $w, 'parsed' => (new UserAgent)->parse($ua, $w), 'class' => (new BotDetector)->classify($ua) ?? ''];
    }
}
foreach ($refs as $r) {
    foreach ($queries as $q) {
        $out['sources'][] = ['ref' => $r, 'query' => (object) $q, 'out' => (new Source)->resolve($r, $q, ['example.com', 'www.example.com'])];
    }
}
foreach ($operators as [$op, $s, $v]) {
    $out['operators'][] = ['op' => $op, 'subject' => $s, 'value' => $v, 'out' => Operator::from($op)->matches($s, $v)];
}
foreach (['Example.COM', ' https://www.Example.com:8080/a ', 'example.com.', '*.Example.com', '', 'a/b'] as $h) {
    $out['hosts'][] = ['in' => $h, 'out' => Project::normalizeHost($h)];
}
foreach (['semalt.com', 'x.semalt.com', 'notsemalt.com', 'SEMALT.com'] as $d) {
    $out['spam'][] = ['in' => $d, 'out' => (new BotDetector)->isSpamReferrer($d)];
}
$out['uint60'] = (string) Salts::toUInt60(hash('sha256', 'salt|project|203.0.113.5|agent'));
echo json_encode($out, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR), "\n";
