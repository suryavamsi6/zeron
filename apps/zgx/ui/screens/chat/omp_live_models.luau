-- Native read-only browse. Changing tabs, viewing rows or closing this
-- dialog never changes chat configuration or sends a model command.
local Button = require("@ds/button")
local Dialog = require("@ds/dialog").Dialog
local route = require("@app/screens/shell/route")
local store = require("@app/screens/chat/store")
local devices = require("@account/sessions")

local owner = ui.state("chat_omp_model_browser_owner", nil :: string?)
local showing = ui.state("chat_omp_model_browser_open", false)
local result = ui.state("chat_omp_model_browser_result", nil :: any)
local selected = ui.state("chat_omp_model_browser_mode", "recent")
local pending = 0
local M = {}

function M.allowed(chat: string): boolean
	local session = store.session:get()
	return session ~= nil and session.id == chat and session.state == "ready"
		and session.harness == "omp" and (session.device == nil or session.device == devices.here:get())
end

function M.available(): boolean
	local page = route.current:get()
	return page.name == "session" and page.session ~= nil and M.allowed(page.session)
end

M.request = function(chat: string, mode: string): any
	return ui.call("chat.omp_model_browser", { session = chat, mode = mode })
end

local function close()
	pending += 1
	owner:set(nil)
	result:set(nil)
	showing:set(false)
end

local function load(chat: string, mode: string)
	pending += 1
	local ticket = pending
	selected:set(mode)
	result:set({ loading = true })
	local function current(): boolean
		local page = route.current:peek()
		return pending == ticket and showing:peek() and selected:peek() == mode
			and page.name == "session" and page.session == chat and M.allowed(chat)
	end
	M.request(chat, mode):after(function(value: any)
		if current() then
			result:set(value)
		end
	end, function()
		if current() then
			result:set({ unavailable = true })
		end
	end)
end

function M.open()
	local page = route.current:peek()
	if page.name ~= "session" or not page.session or not M.allowed(page.session) then
		return
	end
	owner:set(page.session)
	showing:set(true)
	load(page.session, "recent")
end

ui.command {
	id = "chat.omp_model_browser",
	title = "Browse live Oh My Pi models",
	run = M.open,
}

function M.view(which: () -> string?): Node
	ui.effect(function()
		local chat = owner:get()
		local page = route.current:get()
		if chat and (not showing:get() or page.name ~= "session" or page.session ~= chat or not M.allowed(chat)) then
			close()
		end
	end)
	return ui.presence(function()
		local chat = owner:get()
		return if chat ~= nil and chat == which() then chat else nil
	end, function(chat: string)
		local function busy(): boolean
			local view = result:get()
			return view ~= nil and view.loading == true
		end
		local function mode_button(text: string, mode: string): Node
			return Button {
				text,
				id = "omp-live-model-" .. mode,
				tone = "ghost",
				size = "sm",
				disabled = busy,
				on_click = function()
					if showing:peek() and selected:peek() ~= mode then
						load(chat, mode)
					end
				end,
			}
		end
		return Dialog {
			open = showing,
			title = "Live Oh My Pi models",
			body = "Read-only. To change models, close this view and use the usual picker or the Oh My Pi terminal.",
			size = "lg",
			cancel = "Close",
			build = function()
				return ui.column {
					w_full = true,
					gap = "$space.2",
					ui.row {
						gap = "$space.2",
						mode_button("Recent", "recent"),
						mode_button("Quick roles", "roles"),
					},
					ui.presence(function() return result:get() end, function(view: any)
						if not view or view.loading then
							return ui.text { "Loading live models…" }
						end
						if view.unavailable then
							return ui.column {
								gap = "$space.2",
								ui.text { "Live models need this local Oh My Pi 19.8.3 or newer conversation to be idle and connected.", wrap = true },
								Button { "Retry", tone = "ghost", size = "sm", on_click = function() load(chat, selected:peek()) end },
							}
						end
						local rows = view.rows or {}
						local recent = view.recent or 0
						local roles = selected:peek() == "roles"
						local list: { Node } = {}
						if #rows == 0 then
							table.insert(list, ui.text { if roles then "No quick roles are available." else "No models are available.", wrap = true })
						end
						for i, row in ipairs(rows) do
							if i == 1 or (not roles and recent > 0 and i == recent + 1) then
								local label = if roles then "Quick roles" elseif recent == 0 then "Models" elseif i == 1 then "Recent models" else "Other models"
								table.insert(list, ui.text { label, heading = 3, color = "$text.secondary" })
							end
							local tag = if roles and row.role then row.role else table.concat(row.labels or {}, " · ")
							local effort = if roles and row.roleEffort then " · " .. row.roleEffort else ""
							table.insert(list, ui.column {
								w_full = true,
								min_w = 0,
								gap = "$space.1",
								py = "$space.1",
								ui.text { row.name, literal = true, wrap = true },
								ui.text { row.provider .. "/" .. row.id, literal = true, wrap = true, color = "$text.secondary" },
								if tag ~= "" then ui.text { tag .. effort, literal = true, wrap = true, color = "$text.secondary" } else nil,
							})
						end
						if type(view.total) == "number" and view.total > #rows then
							table.insert(list, ui.text { string.format("Showing %d of %d.", #rows, view.total), color = "$text.secondary" })
						end
						return ui.column { w_full = true, gap = "$space.2", table.unpack(list) }
					end),
				}
			end,
		}
	end)
end

return M
