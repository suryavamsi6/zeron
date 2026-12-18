-- Native ZGX layout fixture. All published evidence below is synthetic;
-- none of these callbacks use GitHub, Git, a command or a checkout.
local ds = require("@ds")
local Card = require("@ds/pull_request_card")
local Motion = require("@ds/motion")
ds.setup()
ui.theme.follow_system(false)
ui.theme.current:set("zeron-light")

local phase = ui.state("fixture_pr_phase", "idle")
local width = ui.state("fixture_pr_width", 600)
local checks = ui.state("fixture_pr_checks", false)
local created = ui.state("fixture_pr_creates", 0)
local viewed = ui.state("fixture_pr_views", 0)
local measured = ui.state("fixture_pr_dock_height", 0)
local reserved = ui.state("fixture_pr_dock_target", 0)
local function review()
	local s = phase:get()
	return {
		stage = s, repo = "acme/webapp", head = "feat/session-refresh", base = "main",
		title = "Refresh sessions in the auth middleware",
		ahead = if s == "checking" then nil else 3,
		result = if s == "created" then { url = "https://github.com/acme/webapp/pull/128" } else nil,
		commits = if s == "checking" then nil else {
			{ sha = "d29f50a", title = "Add session refresh tests", lane = 1 },
			{ sha = "5be27d0", title = "Read sessions with the current key", lane = 1 },
			{ sha = "a3f9c18", title = "Rotate session keys", lane = 1 },
			{ sha = "c70a92b", title = "Refresh sessions near expiry", lane = 1 },
			{ sha = "e83c51a", title = "Add analytics consent banner", lane = 2 },
			{ sha = "62b0e4c", title = "Track checkout funnel events", lane = 2 },
		},
	}
end
ui.command {
	id = "fixture.pr.dark", title = "Fixture dark theme", run = function()
		ui.theme.current:set("zeron-dark")
	end,
}
ui.command {
	id = "fixture.pr.light", title = "Fixture light theme", run = function()
		ui.theme.current:set("zeron-light")
	end,
}
ui.command {
	id = "fixture.pr.reduced", title = "Fixture reduced motion", run = function()
		Motion.reduce:set(true)
	end,
}

local Story = ui.component(function()
	local card = Card {
		model = review,
		create = function()
			if phase:peek() == "idle" then checks:set(true); phase:set("checking")
			elseif phase:peek() == "ready" then created:set(created:peek() + 1); phase:set("submitting") end
		end,
		dismiss = function() phase:set("idle") end,
		view = function() viewed:set(viewed:peek() + 1) end,
	}
	return ui.column {
		id = "fixture-pr-viewport", w_full = true, h_full = true, items = "center",
		p = "$space.4", bg = "$surface.base",
		ui.column {
			id = "fixture-pr-flow", w_full = true, max_w = width, min_w = 0, gap = "$space.3",
			ui.text { "Synthetic fixture · no GitHub requests", literal = true, color = "$text.secondary" },
			ds.Composer {
				value = ui.state("fixture_pr_draft", ""),
				model = ui.state("fixture_pr_model", "sonnet" :: string?),
				effort = ui.state("fixture_pr_effort", "medium" :: string?),
				harnesses = { { id = "claude", label = "Claude", mark = "claude" } },
				models = { { value = "sonnet", label = "Sonnet", harness = "claude" } },
				toolbar_id = "fixture-pr-composer-toolbar",
				above_composer = card,
				on_sizes = function(sizes: ds.ComposerSizes)
					measured:set(sizes.presented)
					reserved:set(sizes.target)
				end,
			},
		},
	}
end)
return Story {}
