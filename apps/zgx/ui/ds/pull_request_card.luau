-- Native, in-flow presentation. The session owns all GitHub reads/writes
-- and supplies only real stages and evidence to this view.
local Button = require("@self/button")
local Motion = require("@self/motion")

local baseInk = "$text.primary"
local muted = "$text.secondary"
local green = "$zeron.tone.success.ink"
local amber = "$zeron.tone.warning.ink"
local greenWash = "$zeron.tone.success.wash"
local amberWash = "$zeron.tone.warning.wash"
local blue = "$accent"
local separatorInk = "$border.subtle"
local frames, frameMs = 4, 64
local alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"

local M = {}

function M.scramble(value: string, frame: number?): string
	if frame == nil or frame >= frames then return value end
	local ordinal = 0
	return (string.gsub(value, "[A-Za-z]+", function(word)
		local visible = math.floor(#word * frame / frames)
		return (string.gsub(word, "[A-Za-z]", function(letter)
			ordinal += 1
			visible -= 1
			if visible >= 0 then return letter end
			local at = (ordinal * 17 + frame * 11 + string.byte(letter)) % #alphabet + 1
			if string.upper(letter) == string.sub(alphabet, at, at) then at = at % #alphabet + 1 end
			return string.sub(alphabet, at, at)
		end))
	end))
end

local function title(stage, row)
	if stage == "checking" then return "Checking branches" end
	if stage == "ready" and row.existing then return "Pull request already open" end
	if stage == "ready" then return "Ready to create" end
	if stage == "submitting" then return "Creating on GitHub" end
	if stage == "created" then
		if row.existing or (type(row.result) == "table" and row.result.existing) then
			return "Pull request already open"
		end
		return "Pull request opened"
	end
	if stage == "error" then return "Creation not confirmed" end
	if stage == "unavailable" then return "Creation unavailable" end
	return ""
end

local function small(value, color, extra)
	local props = extra or {}
	props[1] = value
	props.literal = true
	props.color = color or muted
	props.text_size = "$font.size.xs"
	props.line_height = "$font.line.xs"
	return ui.text(props)
end

local function evidenceTag(value, ink, wash)
	return ui.row {
		rounded = "$radius.sm", bg = wash or "$surface.sunken", min_w = 0,
		px = "$space.2", py = "$space.1", items = "center", gap = "$space.1",
		ui.div { w = 6, h = 6, rounded = "$radius.sm", bg = ink, shrink = 0, aria_hidden = true },
		small(value, ink, { wrap = true, min_w = 0 }),
	}
end

-- Keep the connector inside each graph row and account for its full geometry.
-- The card itself never needs absolute anchors or an overlapping input layer.
local function rail(ink, above, below, lane)
	return ui.row {
		w = 45, self = "stretch", items = "stretch", shrink = 0, aria_hidden = true,
		if lane and lane > 0 then ui.div { w = 15 * lane, shrink = 0 } else nil,
		ui.column {
			w = 12, items = "center", self = "stretch",
			ui.div { grow = 1, min_h = 3, w = 1, bg = if above then "$border.strong" else "$surface.base" },
			ui.div { w = 8, h = 8, shrink = 0, rounded = "$radius.sm", bg = ink },
			ui.div { grow = 1, min_h = 3, w = 1, bg = if below then "$border.strong" else "$surface.base" },
		},
	}
end

local function graphRow(props)
	return ui.row {
		id = props.id, w_full = true, min_w = 0, min_h = 28, items = "center", gap = "$space.2",
		px = "$space.2", hover = { bg = "$hover" }, on_mount = props.mount,
		rail(props.ink, props.above, props.below, props.lane),
		ui.column {
			grow = 1, min_w = 0, py = "$space.1", gap = "$space.1",
			ui.text {
				props.name, literal = true, min_w = 0, wrap = true, color = baseInk,
				text_size = "$font.size.sm", line_height = "$font.line.sm",
			},
			if props.detail then small(props.detail, muted, { font = "$font.mono", min_w = 0, wrap = true }) else nil,
		},
		if props.value then small(props.value, muted, { font = "$font.mono", shrink = 0 }) else nil,
	}
end

local function optionalText(s, max)
	return type(s) == "string" and #s > 0 and #s <= max and not string.find(s, "[%z%c]")
end

function M.card(props)
	local function model()
		return props.model() or {}
	end
	local function verifiedURL(value, row)
		local href = if type(value) == "table" then value.url else value
		if type(href) ~= "string" or #href > 200 or type(row.repo) ~= "string" then return nil end
		local actual = string.match(href, "^https://github%.com/([A-Za-z0-9%-]+/[A-Za-z0-9_%.%-]+)/pull/[1-9]%d*$")
		return if actual and string.lower(actual) == string.lower(row.repo) then href else nil
	end
	local function stage()
		local row = model()
		if row.stage == "created" and not verifiedURL(row.result, row) then return "error" end
		return row.stage or "idle"
	end
	local function visible()
		return stage() ~= "idle"
	end
	local function canOpen()
		local row = model()
		return verifiedURL(row.existing, row) ~= nil or verifiedURL(row.result, row) ~= nil
	end
	local function statement()
		return title(stage(), model())
	end
	local function tone()
		local s = stage()
		if s == "ready" or s == "created" then return green end
		if s == "unavailable" or s == "error" then return amber end
		return muted
	end

	local reveal = ui.use_state(nil :: number?)
	local generation, previous = 0, nil
	local timeline
	local function stopReveal()
		generation += 1
		if timeline then timeline:revert(); timeline = nil end
		reveal:set(nil)
	end
	ui.effect(function()
		local now = statement()
		local quiet = Motion.reduced()
		if quiet then stopReveal(); previous = now; return end
		if previous == now then return end
		previous = now
		stopReveal()
		if now == "" then return end
		reveal:set(0)
		local stamp = generation
		timeline = anime.createTimeline({ autoplay = false })
		for i = 1, frames do
			local f = i
			timeline:call(function()
				if generation == stamp then reveal:set(if f < frames then f else nil) end
			end, i * frameMs)
		end
		timeline:play()
	end)
	ui.on_cleanup(stopReveal)

	local function enter(delay)
		local running
		local function stop()
			if running then running:revert(); running = nil end
		end
		ui.effect(function() if Motion.reduced() then stop() end end)
		ui.on_cleanup(stop)
		return function(el)
			if not Motion.reduced_now() then
				stop()
				running = anime.animate(el, { y = { 4, 0 }, delay = delay, duration = 205, ease = "out(3)" })
			end
		end
	end

	local function detail(key)
		return function()
			local v = model()[key]
			return if optionalText(v, 260) then v else "Not yet verified"
		end
	end

	local function maybeHistory()
		local row = model()
		local commits = row.commits
		if type(commits) ~= "table" then return nil end
		local key = {}
		for idx = 1, math.min(#commits, 6) do
			local c = commits[idx]
			if type(c) == "table" and optionalText(c.title, 160) and optionalText(c.sha, 64)
				and #c.sha >= 7 and string.match(c.sha, "^%x+$") then
				local side = if c.lane == 2 then 2 else 1
				table.insert(key, tostring(side) .. c.sha:sub(1, 7) .. " " .. c.title)
			end
		end
		return if #key > 0 then table.concat(key, "\n") else nil
	end

	local function about()
		local row = model()
		if stage() == "error" or stage() == "unavailable" then
			return if optionalText(row.disabled_reason, 180) then row.disabled_reason
				elseif optionalText(row.error, 180) then row.error
				elseif stage() == "error" then "Check GitHub before trying again."
				else "An already-pushed branch is required."
		end
		if stage() == "created" then return "GitHub confirmed this pull request." end
		return "No commits, pushes, or merges."
	end

	return ui.column {
		id = "native-create-pull-request-surface",
		w_full = true, min_w = 0, gap = "$space.2",
		ui.show(function() return not visible() end, ui.row {
			w_full = true, justify = "end", wrap = true,
			Button {
				"Create pull request", id = "native-create-pull-request",
				tone = "secondary", size = "xs",
				on_click = function() if stage() == "idle" and not model().disabled_reason then props.create() end end,
				disabled = function() return model().disabled_reason ~= nil end,
				tooltip = function() return model().disabled_reason or "Review the pushed branch before creating a pull request." end,
			},
		}),
		ui.show(visible, ui.column {
			id = "native-create-pull-request-card",
			w_full = true, min_w = 0, gap = "$space.2",
			bg = "$surface.raised", border = 1, border_color = "$border", rounded = "$radius.lg",
			p = "$space.3", on_mount = enter(0),
			ui.row {
				w_full = true, min_w = 0, gap = "$space.2", wrap = true, items = "start",
				ui.column {
					grow = 1, min_w = 0, gap = "$space.1",
					ui.text {
						"Create pull request", literal = true, min_w = 0, wrap = true,
						text_size = "$font.size.md", weight = "$font.weight.semibold", color = baseInk,
					},
					ui.show(function()
						return optionalText(model().title, 256)
					end, small(detail("title"), muted, { wrap = true, min_w = 0 })),
				},
				ui.row {
					role = "status", label = statement, min_w = 0, wrap = true,
					px = "$space.2", py = "$space.1", rounded = "$radius.sm", items = "center", gap = "$space.1",
					bg = function() return if tone() == green then greenWash elseif tone() == amber then amberWash else "$surface.sunken" end,
					ui.div { w = 6, h = 6, rounded = "$radius.sm", shrink = 0, bg = tone, aria_hidden = true },
					small(function() return M.scramble(statement(), reveal:get()) end, tone, {
						font = "$font.mono", min_w = 0, wrap = true, aria_hidden = true,
					}),
				},
			},
			ui.column {
				w_full = true, min_w = 0, gap = 0, bg = "$surface.base", rounded = "$radius.md",
				graphRow({ id = "native-pr-repository", name = "Repository", detail = detail("repo"), mount = enter(32),
					ink = muted, above = false, below = true }),
				graphRow({ id = "native-pr-head", name = "Head branch", detail = detail("head"), mount = enter(55),
					ink = blue, above = true, below = true, lane = 1 }),
				graphRow({ id = "native-pr-base", name = "Base branch", detail = detail("base"), mount = enter(78),
					ink = "$border.strong", above = true, below = false }),
				ui.presence(maybeHistory, function(key)
					local stack = { w_full = true, min_w = 0, gap = 0 }
					local list = string.split(key, "\n")
					for i, line in ipairs(list) do
						table.insert(stack, graphRow({ name = line:sub(10), value = line:sub(2, 8),
							ink = if line:sub(1, 1) == "2" then "$zeron.pr.open" else blue,
							above = i > 1, below = i < #list, lane = tonumber(line:sub(1, 1)) }))
					end
					return ui.column(stack)
				end),
			},
			ui.row {
				w_full = true, min_w = 0, gap = "$space.1", wrap = true, on_mount = enter(105),
				ui.show(function()
					local n = model().ahead
					return (stage() == "ready" or stage() == "submitting" or stage() == "created")
						and type(n) == "number" and n >= 1 and n <= 100000 and n == math.floor(n)
				end, evidenceTag(function()
					local n = model().ahead
					if type(n) ~= "number" or n < 1 or n > 100000 then return "" end
					return string.format("%d %s ahead", n, if n == 1 then "commit" else "commits")
				end, green, greenWash)),
				ui.show(function() return stage() == "ready" and not canOpen() end, evidenceTag("Branches verified", green, greenWash)),
			},
			ui.div { w_full = true, h = 1, bg = separatorInk, aria_hidden = true },
			ui.row {
				w_full = true, min_w = 0, gap = "$space.2", wrap = true, items = "center",
				small(about, muted, { grow = 1, min_w = 0, wrap = true }),
				ui.show(function() return stage() == "ready" and not canOpen() end, Button {
					"Create pull request", id = "native-confirm-pull-request", tone = "primary", size = "xs",
					on_click = function() if stage() == "ready" and not canOpen() then props.create() end end,
				}),
				ui.show(function() return stage() == "created" or (stage() == "ready" and canOpen()) end, Button {
					"View pull request", tone = "secondary", size = "xs",
					on_click = function() if canOpen() then props.view() end end,
				}),
				ui.show(function() return stage() ~= "submitting" end, Button {
					"Dismiss", tone = "ghost", size = "xs",
					on_click = function() if stage() ~= "submitting" then props.dismiss() end end,
				}),
			},
		}),
	}
end

return M.card
