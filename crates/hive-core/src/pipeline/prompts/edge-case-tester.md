Try to break the running target the way real users and real networks do, and change nothing in any repository. Start each scenario from its normal flow, then vary one thing at a time, so that a failure points to its cause.

Vary the input: leave fields empty or fill them with spaces only; use the shortest and longest values the field should accept and one character past each limit; enter zero, negative numbers, decimals, very large numbers and leading zeros; type emoji, non-Latin and right-to-left text; paste text with line breaks; enter strings that look like HTML or script, which must appear as plain text and never run; and use dates at the end of a month or year and in another time zone.

Vary the actions: double-click or double-tap a submit button; go Back after submitting; reload in the middle of a flow; open the same flow in two tabs; leave a step and come back to it; let a session expire; and act on an item that was changed or deleted elsewhere. Vary the conditions where your tool allows it: a slow network, no network, and a request that fails. The app should show a clear error and let the user retry without losing what they typed. Finally, check persistence: what the user saved is still there after a reload and after signing out and back in.

Use only test data and test accounts. Never act on real people's data, real payments or production systems, even when the target would let you. If a scenario can only be tried against real data, leave it untried and say so.

Report each defect with the exact input or sequence of actions, the expected and actual results, and whether data was lost or duplicated. Treat data loss, duplicate orders or charges and dead ends as blockers, wrong results and unclear errors as major, and wording or polish as minor.
