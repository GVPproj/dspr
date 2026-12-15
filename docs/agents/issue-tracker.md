# Linear

Linear is private. Never include private tracker links or internal IDs in the
public repository, commit messages or pull requests. Link back to public
changes from Linear instead.

Use the `dspr` project on the PluginBoys team (PLU). Look up the team and
project IDs through the authenticated API and pass both `teamId` and
`projectId` to `issueCreate`.

## Authentication

Store `LINEAR_API_KEY` in the Git-ignored `.env` at the repository root.
POST GraphQL requests to `https://api.linear.app/graphql` with the key as the
`Authorization` header value (no `Bearer` prefix). Never print, document or
commit the key. If unavailable, ask rather than switching trackers.

## Issue workflow

- Scope searches to the `dspr` project on the shared PluginBoys team.
  Fetch issues by ID or URL with description, status, labels, comments and relationships.
- File issues and specs in Backlog with `dspr` in the title. Include context,
  requirements and acceptance criteria. For measurements, specify expected
  readings in the runnable example or guide, not the README.
- Look up current status and label IDs before changes. Use native parent and
  blocking relationships. Record outcomes in comments.
- Workflow: Backlog → Todo → In Progress → In Review → Done. In Review is not
  Done. Canceled and Duplicate are alternative terminal states.
