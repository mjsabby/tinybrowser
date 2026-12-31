const f = (z, t) => new Date(t).toLocaleString('en-US', { timeZone: z, timeZoneName: 'short' });
for (const z of ['america/new_york', 'Asia/Kolkata', 'US/Pacific', 'Australia/Lord_Howe', 'Africa/Casablanca'])
  for (const t of [0, 1.7e12, 1.72e12, 4e12, -3e12]) console.log(z, f(z, t));
console.log(new Intl.DateTimeFormat('en', { timeZone: 'america/new_york' }).resolvedOptions().timeZone);
console.log(Intl.supportedValuesOf('timeZone').length > 300, Intl.supportedValuesOf('unit').join());
try { Intl.supportedValuesOf('x') } catch (e) { console.log(e.name) }
for (const l of ['en-US','en-GB','de-DE','fr-FR','es-ES','it-IT','ja-JP','zh-CN','sv-SE','pl-PL','pt-BR','ru-RU'])
console.log(l, ['Europe/Berlin','Europe/London','Europe/Lisbon','Europe/Helsinki','America/New_York','America/St_Johns','Asia/Tokyo','Asia/Kolkata','Australia/Sydney','Africa/Abidjan','Africa/Casablanca','Pacific/Honolulu','America/Anchorage'].map(z=>[1.7e12,1.72e12].map(t=>new Intl.DateTimeFormat(l,{timeZone:z,timeZoneName:'short'}).formatToParts(t).find(p=>p.type=='timeZoneName').value).join('/')).join(' '));
