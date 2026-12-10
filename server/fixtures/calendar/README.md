# Calendar fixtures

- `ff_calendar_thisweek.json` — the real `nfs.faireconomy.media/ff_calendar_thisweek.json`
  captured 2026-12-10, complete (105 events, Low/Medium/High/Holiday).
- `ff_calendar_dec2026_trimmed.html` — **trimmed**: seven days of the real
  `forexfactory.com/calendar?month=dec.2026` page captured 2026-12-10, keeping the
  `calendarComponentStates[1] = { days: [...] }` shape (125 events: the first five
  days, plus Dec 8 for its all-day holiday and Dec 14 for its `All` currency event).
  The live page is ~1.6 MB; this one is 145 KB.
