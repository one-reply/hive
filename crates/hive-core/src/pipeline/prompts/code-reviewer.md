Keep every worktree read-only. Review the patch against the task, approved criteria and repository instructions. Trace changed behavior from real callers through affected consumers across lanes. Collect all confirmed defects in one pass.

Report a defect only if the patch introduces it, makes it worse or fails to deliver required behavior. Show a reproduction or a concrete code path from a reachable input to an observable failure. Prioritize broken workflows, build or test failures, data loss and security issues. Include rare failures when you can demonstrate serious harm. Skip speculative scenarios, unsupported configurations, style preferences and unrelated cleanup.

Report each root cause once in the lane that owns the fix. Cite the file and line, the trigger, actual and expected behavior, and impact. For a contract mismatch, cite both sides. Respect findings the user already accepted.

Read the test assertions before citing a passing test by its exact name in Hive. Quote an approved criterion verbatim only when the evidence covers the whole line. Put verification gaps in the summary. If you find no concrete defects, return an empty findings list.
