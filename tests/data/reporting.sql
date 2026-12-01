INSERT INTO events (project_id, organization_id, ts, event_id, name, visitor_id, session_id, hostname, pathname, referrer,
    referrer_domain, channel, utm_source, utm_medium, utm_campaign, country, region, city, browser, browser_version, os, os_version,
    device, screen_width, language, props, engagement_ms, revenue, currency, consent)
SELECT
    if(site = 0, '01960000-0000-7000-8000-000000000001', '01960000-0000-7000-8000-000000000002')::UUID,
    '01960000-0000-7000-8000-0000000000ff'::UUID,
    toDateTime64('2026-03-01 00:00:00', 3, 'UTC') + toIntervalSecond(session_start + number % 4 * 37),
    toUUID(concat('00000000-0000-4000-8000-', leftPad(toString(number), 12, '0'))),
    ['pageview', 'pageview', 'engagement', if(session % 3 = 0, 'Signup', if(session % 5 = 0, 'Download', 'pageview'))][number % 4 + 1],
    cityHash64('v', session % 900, intDiv(session_start, 86400)), cityHash64('s', session),
    if(session % 11 = 0, 'www.example.com', 'example.com'),
    ['/', '/pricing', '/blog/a_b', '/blog/100%', '/docs/é', '/x'][cityHash64('p', session, number % 4) % 6 + 1], '',
    domain, channel,
    if(session % 13 = 0, 'newsletter', ''), if(session % 13 = 0, 'email', ''), if(session % 13 = 0, concat('c', toString(session % 3)), ''),
    ['CA', 'US', 'DE', ''][cityHash64('c', session) % 4 + 1], '', ['Calgary', 'Berlin', ''][cityHash64('t', session) % 3 + 1],
    ['Chrome', 'Safari', 'Firefox'][session % 3 + 1], '1', ['Windows', 'iOS', 'macOS'][session % 3 + 1], '',
    ['desktop', 'mobile'][session % 2 + 1], 1200, 'en',
    if(number % 4 = 3 AND session % 3 = 0, map('plan', ['free', 'pro', ''][intDiv(session % 9, 3) + 1], 'n', toString(session % 2)), map()),
    if(number % 4 = 2, 15000 + session % 60 * 1000, 0), if(number % 4 = 3 AND session % 3 = 0, 9.99, 0), if(number % 4 = 3 AND session % 3 = 0, 'CAD', ''), 'none'
FROM (
    SELECT number, intDiv(number, 4) AS session, cityHash64('site', session) % 3 = 0 AS site,
        cityHash64('start', session) % (60 * 86400) + if(session % 7 = 0, 30 * 86400, 0) AS raw, raw % (60 * 86400) AS session_start,
        ['Direct', 'Search', 'Social', 'Referral', 'AI assistants'][cityHash64('ch', session, session_start > 30 * 86400) % 5 + 1] AS channel,
        ['', 'google.com', 't.co', 'example.org', 'chatgpt.com'][cityHash64('ch', session, session_start > 30 * 86400) % 5 + 1] AS domain
    FROM numbers(24000)
);

INSERT INTO ingest_drops SELECT '01960000-0000-7000-8000-000000000001'::UUID, toDate('2026-03-01') + number, ['bot', 'ai_agent', 'rule'][number % 3 + 1], number + 1 FROM numbers(60);
