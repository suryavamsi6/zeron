-- Native shell fixture: all PR replies here are synthetic, and the only
-- actions are the actions wired below. No checkout or network is accessed.
local PR = require("@app/screens/chat/pull_request")
local store = require("@app/screens/chat/store")
local sessions = require("@account/sessions")
local prep = ui.state("fixture_shell_pr_prepares", 0)
local submit = ui.state("fixture_shell_pr_submits", 0)
local reads = ui.state("fixture_shell_pr_reads", 0)
local receipt = "1b96370b-cf27-43e8-a7b6-1aa758c867be"
local url = "https://github.com/acme/webapp/pull/128"
local bind = PR.new
PR.new = function(scope, _, publish, open)
	return bind(scope, function(action, params)
		return {
			after = function(_, ok)
				assert(params.session == "s2", "the focused chat owns the action")
				if action == "chat.prepare_create_pr" then
					assert(params.token == nil)
					prep:set(prep:peek() + 1)
					ok({ state = "ready", repo = "acme/webapp", head = "feat/session-refresh", base = "main",
						title = "Refresh sessions in the auth middleware", ahead = 3, token = "fake-fixture-only" })
				elseif action == "chat.pr_status" then
					assert(params.receipt == receipt and params.url == nil)
					reads:set(reads:peek() + 1)
					if reads:peek() == 1 then
						ok({ state = "verified", number = 128, url = url, prState = "open",
							mergeability = "conflicting", ci = { state = "pending", totalCount = 3 } })
					else
						ok({state = "verified", number = 128, url = url, prState = "merged",
							mergeability = "unknown", ci = { state = "passed", totalCount = 3 } })
					end
				else
					assert(action == "chat.create_pr" and params.token == "fake-fixture-only")
					submit:set(submit:peek() + 1)
					ok({ state = "created", url = url, number = 128, receipt = receipt })
				end
			end,
		}
	end, publish, open)
end
ui.command {
	id = "fixture.pr.enable", title = "Synthetic local checkout and transcript",
	run = function()
		local s = table.clone(store.session:peek() or {})
		assert(s.id == "s2")
		local now = sessions.now:peek()
		s.cwd, s.device, s.project = "/fixture/source", now.here, "fixture-pr-project"
		local projects = table.clone(now.projects)
		table.insert(projects, { id = s.project, name = "Fixture", path = s.cwd,
			device = s.device, git = true, github = "acme/webapp" })
		sessions.now:set_key("projects", projects)
		store.session:set(s)
		local messages = {}
		for i = 1, 15 do
			table.insert(messages, { id = `fixture-{i}`, role = "assistant", text = `Synthetic transcript line {i}`, model = "Example" })
		end
		table.insert(messages, { id = "fixture-tail", role = "assistant", text = "Last verified transcript line", model = "Example" })
		store.messages:set(messages)
	end,
}
return require("./chat_fixture")
