local ds = require("@ds")
ds.setup()
local store = require("@app/screens/chat/store")
local NativeChild = require("@app/screens/chat/native_child")
local children = ui.shared("chat.subagents", {})
local calls = ui.state("worker_calls", "")
local supported = false

(store :: any).native_child_control = function(chat, child, action, text)
	return { after = function(_, ok)
		if action == "available" then
			ok(supported)
		else
			calls:set(`{calls:peek()}{chat}/{child}/{action}/{text or ""};`)
			ok(true)
		end
	end }
end
ui.command { id = "unsupported", title = "Unsupported worker", run = function()
	supported = false
	children:set({ { ref = "p--sub--a", title = "tests", status = "running" } })
end }
ui.command { id = "eligible", title = "Eligible worker", run = function()
	supported = true
	children:set({ { ref = "p--sub--a", title = "live tests", status = "running" } })
end }
ui.command { id = "finished", title = "Finished worker", run = function()
	children:set({ { ref = "p--sub--a", title = "tests", status = "done" } })
end }

return ui.column { w_full = true, h_full = true, NativeChild { parent = "p", child = "p--sub--a" } }
