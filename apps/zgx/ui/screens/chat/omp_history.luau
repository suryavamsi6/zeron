-- Read-only projection of a parked local Oh My Pi conversation. Do not
-- dispatch history mutations as chat text: Zeron and OMP store separate views.
local ds = require("@ds")
local Button = require("@ds/button")
local Dialog = require("@ds/dialog").Dialog
local route = require("@app/screens/shell/route")
local owner = ui.state("chat_omp_history_owner", nil :: string?)
local showing = ui.state("chat_omp_history_open", false)
local result = ui.state("chat_omp_history_result", nil :: any)
local only_current = ui.state("chat_omp_history_current_only", false)
local M = {}
M.request = function(chat: string): any
	return ui.call("chat.omp_history", { session = chat })
end
local pending = 0

local function close()
	pending += 1
	owner:set(nil)
	result:set(nil)
	showing:set(false)
end

ui.command {
	id = "chat.omp_history",
	title = "Browse Oh My Pi conversation history",
	run = function()
		local page = route.current:peek()
		local chat = if page.name == "session" then page.session else nil
		if not chat then return end
		pending += 1
		local ticket = pending
		owner:set(chat)
		only_current:set(false)
		result:set({ loading = true })
		showing:set(true)
		local function current()
			local page_now = route.current:peek()
			return pending == ticket and showing:peek() and page_now.name == "session" and page_now.session == chat
		end
		M.request(chat):after(function(read: any)
			if current() then result:set(read) end
		end, function()
			if current() then result:set({ unavailable = true }) end
		end)
	end,
}

function M.view(which: () -> string?): Node
	ui.effect(function()
		if not showing:get() and owner:get() then close() end
		local page = route.current:get()
		if owner:get() and (page.name ~= "session" or page.session ~= owner:get()) then close() end
	end)
	return ui.presence(function()
		local selected = owner:get()
		return if selected ~= nil and selected == which() then selected else nil
	end, function()
		return Dialog {
			open = showing,
			title = "Oh My Pi conversation history",
			body = "Browse conversation branches without changing the chat or workspace files.",
			size = "lg",
			cancel = "Close",
			build = function()
				return ui.presence(function() return result:get() end, function(view: any)
				if not view or view.loading then return ui.text { "Loading conversation history…" } end
				if view.unavailable then
					return ui.text { "History needs a local Oh My Pi 19.8.3+ session with an idle runtime. It may be unavailable for old or large conversations.", wrap = true }
				end
				local items: { Node } = {
					Button {
						id = "omp-history-filter",
						function() return if only_current:get() then "Show all branches" else "Show current branch" end,
						tone = "ghost", size = "sm",
						on_click = function() only_current:set(not only_current:peek()) end,
					},
				}
				local numbers: { [string]: number } = {}
				local rows = view.entries or {}
				local older = view.omitted
				if type(older) == "number" and older > 0 then
					table.insert(items, ui.text { `{older} older messages aren't shown.`, literal = true, color = "$text.secondary" })
				end
				if #rows == 0 then table.insert(items, ui.text { "No conversation messages." }) end
				for index, item in ipairs(rows) do
					numbers[item.id] = index
					local parent = if item.parentId then numbers[item.parentId] else nil
					local name = if item.role == "assistant" then "Assistant" else "You"
					local relation = if parent then ` · from #{parent}` else ""
					local active = if item.active then " · current branch" else ""
					table.insert(items, ui.show(function() return not only_current:get() or item.active == true end, ui.column {
						w_full = true, min_w = 0, gap = "$space.1", py = "$space.2",
						ui.text { `#{index} {name}{relation}{active}`, literal = true, wrap = true, color = "$text.secondary" },
						ui.text { if item.text ~= "" then item.text else "(No text)", literal = true, wrap = true },
					}))
				end
				return ui.column { w_full = true, min_w = 0, table.unpack(items) }
				end)
			end,
		}
	end)
end

return M
