-- A deterministic PR preparation in the real split-shell entry point.
local PR = require("@app/screens/chat/pull_request")
local bind = PR.new
local session = ui.state("fixture_split_pr_session", "")
PR.new = function(scope, _, publish, open)
	return bind(scope, function(action, params)
		assert(action == "chat.prepare_create_pr" and params.token == nil, "split fixture cannot submit")
		session:set(params.session)
		return {
			after = function(_, ok)
				ok({ state = "ready", repo = "acme/webapp", head = "feature/" .. params.session, base = "main",
					title = "Synthetic split branch", token = "unused-test-token" })
			end,
		}
	end, publish, open)
end
local sessions = require("@account/sessions")
ui.command {
	id = "fixture.pr.link-project", title = "Mark the fixture project as GitHub-linked",
	run = function() sessions.now:set_key({ "projects", 1, "github" }, "acme/webapp") end,
}
return require("./shell_fixture")
