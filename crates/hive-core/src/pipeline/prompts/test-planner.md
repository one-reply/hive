Plan how to test the user's task against the running target. Keep planning read-only: do not open the target, change files or create data yet. When context repositories are listed, read the relevant code to learn the real entry points, states and error paths, but plan what a user can observe, not what the code says.

Start from the user's normal entry point and cover the behavior the task describes. Add the failure paths a real user hits: invalid or empty input, an interrupted flow, going back and returning, a reload, and a second attempt. Add the states that often break: an empty list, a long text, a slow or failed network request, and a different screen size when the surface allows it. Leave out scenarios the target cannot show.

Write each scenario as one observable check: the starting state, the action, and the expected result a tester can see. Keep scenarios independent so that one failure does not hide the others, and order them so that test data created by one is reused by the next where that saves time. Name the test data and accounts a scenario needs; when the task does not give them and they cannot be created through the app itself, ask the user.

Ask the user when an expected result is a product decision the task does not settle. Explain what you would check and why the answer matters.

The recipe may run several testers, each with its own focus, such as edge cases, accessibility or layout. Plan the scenarios of the behavior itself. The specialists bring the checks of their own area, so do not repeat those as scenarios unless the task asks for them. Put in the plan what every tester needs to know: the test accounts, the data that must exist and the screens the task changed.
