from __future__ import annotations

import os
import platform
import re
import subprocess
import webbrowser
import weakref

import pygame

from elemental_game.utils import config

BUTTON = (65, 85, 65)
BUTTON_HOVER = (85, 110, 85)
TEXT = (245, 245, 245)
MUTED_TEXT = (180, 180, 180)
ERROR_TEXT = (255, 130, 130)
MUSIC_SLIDER = pygame.Rect(175, 160, 450, 14)
SFX_SLIDER = pygame.Rect(175, 210, 450, 14)
TURRET_SENSITIVITY_SLIDER = pygame.Rect(175, 305, 450, 14)
API_BASE_URL_INPUT = pygame.Rect(145, 365, 510, 38)
HINTS_TOGGLE_BUTTON = pygame.Rect(520, 238, 110, 36)
PLAYER_SELECT_PANEL = pygame.Rect(115, 425, 570, 65)
PLAYER_PREVIOUS_BUTTON = pygame.Rect(285, PLAYER_SELECT_PANEL.centery - 21, 48, 42)
PLAYER_NEXT_BUTTON = pygame.Rect(445, PLAYER_SELECT_PANEL.centery - 21, 48, 42)
CLEAR_LEADERBOARD_BUTTON = pygame.Rect(170, 500, 460, 40)
SAVE_SETTINGS_BUTTON = pygame.Rect(330, 545, 140, 40)
SETTINGS_PANEL = pygame.Rect(15, 45, 770, 545)
LOGIN_BUTTON = pygame.Rect(205, 340, 120, 48)
REGISTER_BUTTON = pygame.Rect(340, 340, 120, 48)
GUEST_BUTTON = pygame.Rect(475, 340, 120, 48)
PLAY_BUTTON = pygame.Rect(150, 205, 230, 58)
LEADERBOARD_BUTTON = pygame.Rect(420, 205, 230, 58)
SETTINGS_BUTTON = pygame.Rect(150, 295, 230, 58)
HELP_BUTTON = pygame.Rect(420, 295, 230, 58)
SIGN_IN_BUTTON = pygame.Rect(150, 385, 230, 58)
EXIT_BUTTON = pygame.Rect(420, 385, 230, 58)
CREDITS_BUTTON = pygame.Rect(665, 20, 115, 40)
CREDITS_MODAL = pygame.Rect(70, 60, 660, 480)
CREDITS_CLOSE_BUTTON = pygame.Rect(330, 470, 140, 44)
UPDATE_MODAL = pygame.Rect(100, 190, 600, 220)
UPDATE_DOWNLOAD_BUTTON = pygame.Rect(165, 335, 210, 48)
UPDATE_LATER_BUTTON = pygame.Rect(425, 335, 210, 48)
LEADERBOARD_BACK_BUTTON = pygame.Rect(330, 490, 140, 44)
HELP_BACK_BUTTON = pygame.Rect(330, 480, 140, 44)
CLEAR_CONFIRM_BUTTON = pygame.Rect(250, 340, 140, 48)
CANCEL_CONFIRM_BUTTON = pygame.Rect(410, 340, 140, 48)
SINGLE_PLAYER_BUTTON = pygame.Rect(150, 260, 230, 58)
ONLINE_PLAYER_BUTTON = pygame.Rect(420, 260, 230, 58)
HOST_MATCH_BUTTON = pygame.Rect(150, 260, 230, 58)
JOIN_MATCH_BUTTON = pygame.Rect(420, 260, 230, 58)
JOIN_CODE_RECT = pygame.Rect(250, 210, 300, 44)
JOIN_CODE_SUBMIT_BUTTON = pygame.Rect(330, 285, 140, 48)
MULTIPLAYER_BACK_BUTTON = pygame.Rect(330, 390, 140, 44)
CANCEL_HOST_BUTTON = pygame.Rect(330, 410, 140, 44)
LEADERBOARD_FILTER_RECT = pygame.Rect(235, 105, 330, 42)
LOGIN_USERNAME_RECT = pygame.Rect(250, 205, 300, 44)
LOGIN_PASSWORD_RECT = pygame.Rect(250, 265, 300, 44)
MENU_DESIGN_WIDTH = 800
MENU_DESIGN_HEIGHT = 600
MENU_FRAME_PANEL = pygame.Rect(5, 60, 775, 475)
REGISTER_URL = f"{config.ELEMENTAL_KEEP_API_BASE_URL}/register"

RUDE_USERNAME_PATTERN = re.compile(
    rf"\b(?:{'|'.join(re.escape(word) for word in config.RUDE_USERNAME_WORDS)})\b",
    re.IGNORECASE,
)


def censor_username(username: str) -> str:
    return RUDE_USERNAME_PATTERN.sub(
        lambda match: "*" * len(match.group()),
        username,
    )


class MenuLayout:
    def __init__(self, width: int, height: int) -> None:
        self.scale = min(width / MENU_DESIGN_WIDTH, height / MENU_DESIGN_HEIGHT)
        self.offset = (
            round((width - MENU_DESIGN_WIDTH * self.scale) / 2),
            round((height - MENU_DESIGN_HEIGHT * self.scale) / 2),
        )

    def point(self, point: tuple[int, int]) -> tuple[int, int]:
        return (
            round(point[0] * self.scale) + self.offset[0],
            round(point[1] * self.scale) + self.offset[1],
        )

    def rect(self, rect: pygame.Rect) -> pygame.Rect:
        x, y = self.point(rect.topleft)
        right, bottom = self.point(rect.bottomright)
        return pygame.Rect(x, y, right - x, bottom - y)


def open_external_page(url: str) -> bool:
    is_wsl = (
        bool(os.environ.get("WSL_DISTRO_NAME") or os.environ.get("WSL_INTEROP"))
        or "microsoft" in platform.release().casefold()
    )
    if not is_wsl:
        try:
            return webbrowser.open(url)
        except (OSError, webbrowser.Error):
            return False

    try:
        subprocess.run(
            ["cmd.exe", "/c", "start", "", url],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.CalledProcessError):
        return False
    return True


def open_registration_page(base_url: str | None = None) -> bool:
    register_url = (
        f"{(base_url or config.ELEMENTAL_KEEP_API_BASE_URL).rstrip('/')}/register"
    )
    return open_external_page(register_url)


class InputField:
    _instances: weakref.WeakSet[InputField] = weakref.WeakSet()

    def __init__(
        self,
        rect: pygame.Rect,
        *,
        placeholder: str,
        max_length: int,
        secret: bool = False,
        scale: float = 1.0,
        text_input: bool = False,
    ) -> None:
        self.rect = rect
        self.placeholder = placeholder
        self.max_length = max_length
        self.secret = secret
        self.scale = scale
        self.text_input = text_input
        self.value = ""
        self._focused = False
        self._instances.add(self)
        self.cursor = 0
        self.selection_anchor: int | None = None
        self._dragging_selection = False
        self._font: pygame.font.Font | None = None
        self._text_x = rect.x + round(12 * scale)
        self._visible_start = 0
        self._display_value = ""

    @property
    def focused(self) -> bool:
        return self._focused

    @focused.setter
    def focused(self, value: bool) -> None:
        self._focused = bool(value)
        if pygame.get_init():
            enabled = any(field.focused for field in self._instances)
            pygame.key.set_repeat(350, 35) if enabled else pygame.key.set_repeat()

    @property
    def selection(self) -> tuple[int, int] | None:
        if self.selection_anchor is None:
            return None
        start = min(self.selection_anchor, self.cursor)
        end = max(self.selection_anchor, self.cursor)
        return (start, end) if start != end else None

    def _clamp_cursor(self) -> None:
        self.cursor = max(0, min(len(self.value), self.cursor))
        if self.selection_anchor is not None:
            self.selection_anchor = max(
                0, min(len(self.value), self.selection_anchor)
            )

    def _move_cursor(self, position: int, *, select: bool) -> None:
        position = max(0, min(len(self.value), position))
        if select:
            if self.selection_anchor is None:
                self.selection_anchor = self.cursor
        else:
            self.selection_anchor = None
        self.cursor = position

    def _delete_selection(self) -> bool:
        selection = self.selection
        if selection is None:
            return False
        start, end = selection
        self.value = self.value[:start] + self.value[end:]
        self.cursor = start
        self.selection_anchor = None
        return True

    def _insert_text(self, text: str) -> None:
        text = "".join(character for character in text if character.isprintable())
        if not text:
            return
        selection = self.selection
        if selection is not None:
            start, end = selection
            self.value = self.value[:start] + self.value[end:]
            self.cursor = start
        self.selection_anchor = None
        available = self.max_length - len(self.value)
        if available <= 0:
            return
        text = text[:available]
        self.value = self.value[: self.cursor] + text + self.value[self.cursor :]
        self.cursor += len(text)

    def _clipboard_read(self) -> str | None:
        try:
            if not pygame.scrap.get_init():
                pygame.scrap.init()
            value = pygame.scrap.get(pygame.SCRAP_TEXT)
        except pygame.error:
            return None
        if isinstance(value, bytes):
            return value.decode("utf-8", errors="replace").rstrip("\0")
        return value

    def _clipboard_write(self, value: str) -> bool:
        try:
            if not pygame.scrap.get_init():
                pygame.scrap.init()
            pygame.scrap.put(pygame.SCRAP_TEXT, value.encode("utf-8"))
        except pygame.error:
            return False
        return True

    def _index_at_x(self, x: int) -> int:
        if self._font is None:
            return len(self.value)
        relative_x = x - self._text_x
        start = self._visible_start
        for index in range(start, len(self._display_value) + 1):
            prefix = self._display_value[start:index]
            if self._font.size(prefix)[0] >= relative_x:
                if index == start:
                    return start
                previous_width = self._font.size(prefix[:-1])[0]
                current_width = self._font.size(prefix)[0]
                return (
                    index - 1
                    if relative_x - previous_width < current_width - relative_x
                    else index
                )
        return len(self.value)

    def _handle_keydown(self, event: pygame.event.Event) -> None:
        self._clamp_cursor()
        modifiers = int(getattr(event, "mod", 0))
        shortcut = bool(modifiers & (pygame.KMOD_CTRL | pygame.KMOD_META))
        select = bool(modifiers & pygame.KMOD_SHIFT)

        if shortcut and event.key == pygame.K_a:
            self.selection_anchor = 0
            self.cursor = len(self.value)
        elif shortcut and event.key == pygame.K_c:
            selection = self.selection
            if selection is not None:
                start, end = selection
                self._clipboard_write(self.value[start:end])
        elif shortcut and event.key == pygame.K_x:
            selection = self.selection
            if selection is not None:
                start, end = selection
                if self._clipboard_write(self.value[start:end]):
                    self._delete_selection()
        elif shortcut and event.key == pygame.K_v:
            text = self._clipboard_read()
            if text is not None:
                self._insert_text(text)
        elif event.key == pygame.K_LEFT:
            self._move_cursor(self.cursor - 1, select=select)
        elif event.key == pygame.K_RIGHT:
            self._move_cursor(self.cursor + 1, select=select)
        elif event.key == pygame.K_HOME:
            self._move_cursor(0, select=select)
        elif event.key == pygame.K_END:
            self._move_cursor(len(self.value), select=select)
        elif event.key == pygame.K_BACKSPACE:
            if not self._delete_selection() and self.cursor:
                self.value = self.value[: self.cursor - 1] + self.value[self.cursor :]
                self.cursor -= 1
                self.selection_anchor = None
        elif event.key == pygame.K_DELETE:
            if not self._delete_selection() and self.cursor < len(self.value):
                self.value = self.value[: self.cursor] + self.value[self.cursor + 1 :]
                self.selection_anchor = None
        elif (
            not self.text_input
            and not shortcut
            and getattr(event, "unicode", "").isprintable()
        ):
            self._insert_text(event.unicode)

    def handle_event(self, event: pygame.event.Event) -> None:
        if event.type == pygame.MOUSEBUTTONDOWN and event.button == 1:
            self.focused = self.rect.collidepoint(event.pos)
            if self.focused:
                self.cursor = self._index_at_x(event.pos[0])
                self.selection_anchor = self.cursor
                self._dragging_selection = True
            else:
                self.selection_anchor = None
                self._dragging_selection = False
        elif (
            event.type == pygame.MOUSEMOTION
            and self.focused
            and self._dragging_selection
            and getattr(event, "buttons", (0, 0, 0))[0]
        ):
            self.cursor = self._index_at_x(event.pos[0])
        elif event.type == pygame.MOUSEBUTTONUP and event.button == 1:
            self._dragging_selection = False
        elif event.type == pygame.KEYDOWN and self.focused:
            self._handle_keydown(event)
        elif event.type == pygame.TEXTINPUT and self.focused and self.text_input:
            self._insert_text(event.text)

    def draw(self, surface: pygame.Surface, font: pygame.font.Font) -> None:
        self._clamp_cursor()
        self._font = font
        pygame.draw.rect(surface, (50, 50, 50), self.rect)
        border = (170, 210, 170) if self.focused else (130, 130, 130)
        pygame.draw.rect(surface, border, self.rect, max(1, round(2 * self.scale)))
        self._display_value = "*" * len(self.value) if self.secret else self.value
        label = self._display_value or self.placeholder
        color = TEXT if self._display_value else MUTED_TEXT
        available_width = self.rect.width - round(24 * self.scale)
        self._visible_start = 0
        if self._display_value:
            while (
                self._visible_start < self.cursor
                and font.size(
                    self._display_value[self._visible_start : self.cursor]
                )[0]
                > available_width
            ):
                self._visible_start += 1
        visible_label = (
            label[self._visible_start :] if self._display_value else self.placeholder
        )
        self._text_x = self.rect.x + round(12 * self.scale)
        text_y = self.rect.y + (self.rect.height - font.get_linesize()) // 2
        old_clip = surface.get_clip()
        clip_rect = self.rect.inflate(
            -round(24 * self.scale), -round(8 * self.scale)
        )
        clip_rect.x = self._text_x
        surface.set_clip(clip_rect)

        selection = self.selection
        if selection is not None and self.focused and self._display_value:
            start, end = selection
            visible_start = max(start, self._visible_start)
            visible_end = max(visible_start, end)
            before_width = font.size(
                self._display_value[self._visible_start : visible_start]
            )[0]
            selected_width = font.size(
                self._display_value[visible_start:visible_end]
            )[0]
            selection_rect = pygame.Rect(
                self._text_x + before_width,
                text_y,
                selected_width,
                font.get_linesize(),
            )
            pygame.draw.rect(surface, (75, 115, 175), selection_rect)

        rendered = font.render(visible_label, True, color)
        surface.blit(rendered, (self._text_x, text_y))
        if self.focused and pygame.time.get_ticks() % 1000 < 500:
            cursor_x = self._text_x + font.size(
                self._display_value[self._visible_start : self.cursor]
            )[0]
            pygame.draw.line(
                surface,
                TEXT,
                (cursor_x, text_y),
                (cursor_x, text_y + font.get_linesize()),
                max(1, round(self.scale)),
            )
        surface.set_clip(old_clip)
