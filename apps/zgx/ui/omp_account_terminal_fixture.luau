ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
require("./settings_stub")
local agent_now = require("@account/agents")
local registry = require("@account/registry") :: any
registry.load = function() end
local normal = require("@app/screens/settings/providers")
local onboarding = require("@app/screens/onboarding/providers")
local edition = ui.shared("edition.omp_only", false)
local scene = ui.state("fixture_omp_account_scene", "settings")
local attempted = ui.state("fixture_omp_login_attempts", 0)
local list = {
	{ id = "omp", name = "Oh My Pi", mark = "omp", installed = true, enabled = true,
		version = "19.8.3", can_add = true, login = "idle", accounts = {} },
	{ id = "codex", name = "Codex", mark = "openai", installed = true, enabled = true,
		version = "1.0", can_add = true, login = "idle", accounts = {} },
}
local function publish(only_omp: boolean)
	agent_now.now:set({ state = "ready", list = if only_omp then { list[1] } else list, accounts = {}, logins = {} } :: any)
end
publish(false)
local agents = agent_now :: any
agents.load = function() end
agents.sign_in = function(id: string)
	if id == "omp" then attempted:set(attempted:peek() + 1) end
end
ui.command {
	id = "fixture.omp.standalone", title = "Show standalone OMP edition",
	run = function()
		edition:set(true)
		publish(true)
		scene:set("standalone")
	end,
}
ui.command {
	id = "fixture.omp.onboarding", title = "Show regular onboarding",
	run = function()
		edition:set(false)
		publish(false)
		scene:set("onboarding")
	end,
}
return ui.column {
	w_full = true, h_full = true,
	ui.presence(function() return scene:get() end, function(page)
		if page == "onboarding" then
			return onboarding { step = 3, count = 3, on_back = function() end, on_continue = function() end }
		end
		return ui.scroll { w_full = true, h_full = true, ui.column { w_full = true, p = "$space.5", normal.view() } }
	end, { w_full = true, h_full = true }),
}
