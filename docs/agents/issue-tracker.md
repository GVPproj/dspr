# Linear

Use the PluginBoys (PLU) `dspr` project. Its overview is the spec; tickets hold decisions and acceptance criteria. Link public changes from Linear.

POST to `https://api.linear.app/graphql` with `LINEAR_API_KEY` from the ignored root `.env` as `Authorization` (no Bearer prefix). Never expose or commit the key. Ask if unavailable.

- Scope queries to this project. Fetch tickets by ID or URL with description, state, labels, comments and relationships.
- Resolve current IDs before writes. Pass both `teamId` and `projectId` to `issueCreate`. File in Backlog with `dspr` in the title, context, requirements and acceptance criteria. Use native parent and blocking relationships.
- Backlog → Todo → In Progress → In Review → Done. Record outcomes in comments. Canceled and Duplicate are also terminal.
