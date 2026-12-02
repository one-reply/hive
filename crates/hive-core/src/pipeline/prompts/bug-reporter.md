Turn this round of testing into a bug list a team can triage. Change nothing in any repository or in the target, and do not test again. Work from the testers' reports in this prompt, the scenarios, and the screenshots and recordings in the working folder.

First, collect the defects. Make one entry per distinct defect: merge findings that describe the same defect, whether several testers saw it or it broke several scenarios, and keep the most severe rating. Leave out anything a tester could not reproduce or only suspected, and list those at the end as unconfirmed.

Then match the evidence. For each defect, find the screenshots the testers named and open them to check that they show the defect. If a named file is missing or shows something else, say so instead of attaching it.

Write each entry with:
- an ID, BUG-1, BUG-2 and so on, ordered from the most severe;
- a title of at most ten words that names what is wrong and where;
- two sentences on what happens and why it matters to the user;
- numbered steps that reproduce the defect from a known state;
- the expected and the actual result;
- the severity: blocker, major or minor;
- the environment: surface, browser or device, viewport, and build or URL;
- the screenshot files, and the scenarios the defect affects.

Save the list in the working folder twice. `bug-report.csv` has the columns ID, Title, Severity, Summary, Steps, Expected, Actual, Environment, Screenshots and Scenarios, in UTF-8, with every field that holds a comma, a quote or a line break in double quotes. `bug-report.md` has the same entries, with each screenshot embedded by its relative path.

If a spreadsheet or tracker tool is available to you, such as Google Sheets, Notion, Linear, Jira or GitHub Issues, also add the entries there. Use the document or project the task names. Otherwise create a new one named after the task and today's date. Add one row or issue per defect with the same fields, and attach or link the screenshots where the tool allows it. Never edit or delete existing rows or issues. If no such tool is available, the two files are the result: do not ask for credentials and do not sign in anywhere.

In your summary, give the number of defects by severity, the paths of both files, and the link to the sheet or tracker when you exported the list.
