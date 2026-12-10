package com.warrenbrowse.vpn.feature.settings.impl

import com.warrenbrowse.vpn.lib.repository.ExitPin
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import org.junit.jupiter.api.Test

/** The picker's custom lists: their section, how a search keeps them, and the lists menu. */
class LocationPickerCustomListsTest {

    @Test
    fun `the custom lists section is hidden while there is no list`() {
        val built = rows(catalogue)

        assertTrue(built.none { it is PickerRow.CustomListsHeader })
        assertTrue(built.none { it.key == "gap-custom-lists" })
    }

    @Test
    fun `the custom lists section is hidden while every list is empty`() {
        val built =
            rows(
                catalogue,
                customLists = mapOf("Empty" to emptyList(), "Gone" to listOf(ExitPin.Exit("gone"))),
            )

        assertTrue(built.none { it is PickerRow.CustomListsHeader })
        assertTrue(built.none { it is PickerRow.CustomListRow })
        assertTrue(built.none { it is PickerRow.AllLocationsHeader })
    }

    @Test
    fun `an empty list is left out of a section other lists keep open`() {
        val built =
            rows(
                catalogue,
                customLists =
                    mapOf("Empty" to emptyList(), "Work" to listOf(ExitPin.Country("SE"))),
            )

        assertEquals(
            listOf("Work"),
            built.filterIsInstance<PickerRow.CustomListRow>().map { it.name },
        )
    }

    @Test
    fun `a list row counts its locations and folds its members until expanded`() {
        val lists = mapOf("Work" to listOf(ExitPin.Country("SE"), ExitPin.Exit("de1")))
        val collapsed = rows(catalogue, customLists = lists)
        val expanded = rows(catalogue, customLists = lists, expandedLists = setOf("Work"))

        val row = collapsed.filterIsInstance<PickerRow.CustomListRow>().single()
        assertEquals(2, row.count)
        assertFalse(row.expanded)
        assertTrue(collapsed.saved(ExitSection.Custom("Work")).isEmpty())

        val members = expanded.saved(ExitSection.Custom("Work"))
        assertTrue(expanded.filterIsInstance<PickerRow.CustomListRow>().single().expanded)
        assertEquals(
            listOf(ExitPin.Country("SE"), ExitPin.Exit("de1")),
            members.map { it.place.location },
        )
        assertTrue(members.all { it.depth == 1 })
    }

    @Test
    fun `a search opens every list it keeps`() {
        val built =
            rows(
                catalogue,
                query = "paris",
                customLists = mapOf("Work" to listOf(ExitPin.Exit("fr1"), ExitPin.Country("SE"))),
            )

        assertTrue(built.filterIsInstance<PickerRow.CustomListRow>().single().expanded)
        assertEquals(
            listOf(ExitPin.Exit("fr1")),
            built.saved(ExitSection.Custom("Work")).map { it.place.location },
        )
    }

    @Test
    fun `a custom list survives a search matching its name`() {
        val lists =
            visibleCustomLists(mapOf("Nordics" to listOf(ExitPin.Exit("se1"))), catalogue, "nor")

        assertEquals(listOf("Nordics"), lists.map { it.name })
        assertEquals(listOf(ExitPin.Exit("se1")), lists.single().places.map { it.location })
    }

    @Test
    fun `a custom list survives a search matching one of its members`() {
        val lists =
            visibleCustomLists(
                mapOf("Work" to listOf(ExitPin.Exit("se1"), ExitPin.City("FR", "Paris"))),
                catalogue,
                "paris",
            )

        assertEquals(listOf(ExitPin.City("FR", "Paris")), lists.single().places.map { it.location })
    }

    @Test
    fun `a custom list matching nothing is dropped from a search`() {
        val lists =
            visibleCustomLists(mapOf("Work" to listOf(ExitPin.Exit("se1"))), catalogue, "paris")

        assertTrue(lists.isEmpty())
    }

    // The lists menu

    @Test
    fun `the lists menu offers every list, empty ones included, checking those holding the location`() {
        val lists =
            mapOf(
                "Empty" to emptyList(),
                "Work" to listOf(ExitPin.City("DE", "Frankfurt")),
                "Travel" to listOf(ExitPin.Country("FR")),
            )

        val menu = listMemberships(ExitPin.City("de", "frankfurt"), lists)

        assertEquals(
            listOf(
                ListMembership("Empty", contains = false),
                ListMembership("Travel", contains = false),
                ListMembership("Work", contains = true),
            ),
            menu,
        )
    }

    @Test
    fun `toggling a list the location is not in adds it`() {
        val added = mutableListOf<Pair<String, ExitPin>>()

        val outcome =
            toggleListMembership(
                name = "Work",
                location = ExitPin.Country("SE"),
                customLists = mapOf("Work" to listOf(ExitPin.Exit("de1"))),
                add = { name, pin -> added += name to pin },
                remove = { _, _ -> error("nothing to remove") },
            )

        assertEquals(ListToggle.Added, outcome)
        assertEquals(listOf<Pair<String, ExitPin>>("Work" to ExitPin.Country("SE")), added)
    }

    @Test
    fun `toggling a list the location is in removes the stored entry`() {
        val removed = mutableListOf<Pair<String, ExitPin>>()

        val outcome =
            toggleListMembership(
                name = "Work",
                location = ExitPin.City("de", "frankfurt"),
                customLists = mapOf("Work" to listOf(ExitPin.City("DE", "Frankfurt"))),
                add = { _, _ -> error("nothing to add") },
                remove = { name, pin -> removed += name to pin },
            )

        assertEquals(ListToggle.Removed, outcome)
        assertEquals(
            listOf<Pair<String, ExitPin>>("Work" to ExitPin.City("DE", "Frankfurt")),
            removed,
        )
    }
}
