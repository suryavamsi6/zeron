local history = require("@app/screens/chat/omp_history")
local calls = ui.state("omp_history_calls", 0)
local loaded = ui.state("omp_history_answer", false)
local reply = nil
history.request = function(chat)
	assert(chat == "s2")
	calls:set(calls:peek() + 1)
	return { after = function(_, done) reply = done end }
end
ui.command {
	id = "fixture.omp_history_reply", title = "Fake OMP conversation history",
	run = function()
		if reply then
			reply { entries = {
				{ id = "1", role = "user", active = true, text = "Initial question" },
				{ id = "2", role = "assistant", active = false, text = "Alternate answer", parentId = "1" },
				{ id = "3", role = "assistant", active = true, text = "Current answer", parentId = "1" },
			} }
			loaded:set(true)
		end
	end,
}
return require("./chat_fixture")
