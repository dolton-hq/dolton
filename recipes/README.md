# The store of recipes

A recipe says how the application of a repository runs for a team on Dolton: its image,
its settings, its keys, how it knows a person, and where its tools are. The program
holds the recipes of this folder, and it reads newer ones from here.

`dolton install https://github.com/<owner>/<name>` uses the recipe of this folder when
there is one. For another repository, the coding agent of the computer writes the recipe.

## The recipes

| Application | Repository | People | Agents |
| --- | --- | --- | --- |
| Firecrawl | [firecrawl/firecrawl](https://github.com/firecrawl/firecrawl) | One user for the team | 3 tools through its API |
| Open WebUI | [open-webui/open-webui](https://github.com/open-webui/open-webui) | Each person is themself | 3 tools, after an owner sets its token |
| AnythingLLM | [Mintplex-Labs/anything-llm](https://github.com/Mintplex-Labs/anything-llm) | One user for the team | 3 tools, after an owner sets its token |
| LibreChat | [LibreChat-AI/LibreChat](https://github.com/LibreChat-AI/LibreChat) | Its own sign-in | 3 tools, after an owner sets its token |
| SiYuan | [siyuan-note/siyuan](https://github.com/siyuan-note/siyuan) | One user for the team | Its own MCP tools |
| Langfuse | [langfuse/langfuse](https://github.com/langfuse/langfuse) | Its own sign-in | 3 tools through its API |
| OpenSEO | [every-app/open-seo](https://github.com/every-app/open-seo) | One user for the team | Its own MCP tools |
| linkding | [sissbruecker/linkding](https://github.com/sissbruecker/linkding) | Each person is themself | 3 tools through its API |
| Miniflux | [miniflux/v2](https://github.com/miniflux/v2) | Each person is themself | 3 tools through its API |
| TiddlyWiki | [TiddlyWiki/TiddlyWiki5](https://github.com/TiddlyWiki/TiddlyWiki5) | Each person is themself | 3 tools through its API |

## Add one

1. Install the application by its link: `dolton install https://github.com/<owner>/<name>`.
2. Check that it opens, and that an agent can use its tools.
3. Copy `<workspace>/.dolton-agent/installed/<name>/recipe.json` to
   `recipes/<owner>/<name>.json` (small letters), and add it to the list `HELD` in
   `crates/dolton-agent/src/recipe.rs`.
4. Open a pull request. `python3 scripts/ready-check.py store` installs each recipe of
   this folder with real containers.

The whole list of applications that we tried, with what worked:
https://www.usedolton.com/docs/apps/catalog/
