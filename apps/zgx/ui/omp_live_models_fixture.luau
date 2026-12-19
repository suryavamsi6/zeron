local model_browser = require("@app/screens/chat/omp_live_models")
local calls = ui.state("test_omp_live_model_calls", {} :: { string })
local replies: { (any) -> () } = {}
model_browser.allowed = function(chat) return chat == "s2" end
model_browser.request = function(chat, mode)
	assert(chat == "s2")
	local seen = table.clone(calls:peek())
	table.insert(seen, mode)
	calls:set(seen)
	return {
		after = function(_, success)
			table.insert(replies, success)
		end,
	}
end
ui.command {
	id = "fixture.omp_models_recent",
	title = "Deliver fake recent models",
	run = function()
		local reply = table.remove(replies, 1)
		if reply then
			reply { rows = {
				{ provider = "mock", id = "n1", name = "Recent model" },
				{ provider = "mock", id = "n2", name = "Normal model", labels = { "Review label" } },
			}, recent = 1, total = 2 }
		end
	end,
}
ui.command {
	id = "fixture.omp_models_roles",
	title = "Deliver fake quick roles",
	run = function()
		local reply = table.remove(replies, 1)
		if reply then
			reply { rows = {
				{ provider = "mock", id = "n2", name = "Same model", role = "fast", roleEffort = "off", current = true },
				{ provider = "mock", id = "n2", name = "Same model", role = "review" },
			}, recent = 0, total = 2 }
		end
	end,
}
return require("./chat_fixture")
