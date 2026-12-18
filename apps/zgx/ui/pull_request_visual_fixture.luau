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
local function oid(prefix)
	return prefix .. string.rep("0", 40 - #prefix)
end
local function review()
	local s = phase:get()
	return {
		stage = s, repo = "acme/webapp", head = "feat/session-refresh", base = "main",
		title = "Refresh sessions in the auth middleware",
		ahead = if s == "checking" then nil else 6,
		head_sha = if s == "checking" then nil else oid("d29f50a"),
		base_sha = if s == "checking" then nil else oid("62b0e4c"),
		result = if s == "created" then { url = "https://github.com/acme/webapp/pull/128" } else nil,
		commits = if s == "checking" then nil else {
			{ sha = "d29f50a", oid = oid("d29f50a"), parentOids = { oid("5be27d0"), oid("c70a92b") },
				title = "Add session refresh tests", ref = "feat/session-refresh" },
			{ sha = "5be27d0", oid = oid("5be27d0"), parentOids = { oid("a3f9c18") },
				title = "Read sessions with the current key" },
			{ sha = "a3f9c18", oid = oid("a3f9c18"), parentOids = { oid("62b0e4c") },
				title = "Rotate session keys" },
			{ sha = "c70a92b", oid = oid("c70a92b"), parentOids = { oid("e83c51a") },
				title = "Refresh sessions near expiry" },
			{ sha = "e83c51a", oid = oid("e83c51a"), parentOids = { oid("62b0e4c") },
				title = "Add analytics consent banner", ref = "feat/checkout-analytics" },
			{ sha = "62b0e4c", oid = oid("62b0e4c"), parentOids = {},
				title = "Track checkout funnel events", ref = "main" },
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
