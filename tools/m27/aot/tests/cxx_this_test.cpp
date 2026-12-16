// C++ constructors and destructors of a library: on arm64 they return `this` in x0 and the caller goes on with x0, on
// x86_64 they return nothing. std::regex builds a std::locale and asks it for facets right away; without the bridge's
// Kind::ReturnsThis the facets came out as garbage and the first match crashed (Finder, opening Documents).
// Build: clang++ -arch arm64 -O1 -std=c++20, recompile, run; the output has to match cxx_this_test.expected (the native
// x86_64 output).
#include <regex>
#include <string>
#include <cstdio>
int main() {
    const char *pats[] = {"a[0-9]+b", "\\s+x", "[[:alpha:]]+-[\\w.]+", "^(\\d+)([kKmM]?)$", "[^a-c]z"};
    const char *subj[] = {"a123b", "  x", "abc-d.e_f", "512k", "dz", "az"};
    for (auto p : pats)
        for (auto s : subj) {
            std::regex r(p);
            std::cmatch m;
            bool full = std::regex_match(s, m, r);
            std::smatch sm;
            std::string str(s);
            bool part = std::regex_search(str, sm, r);
            printf("%s ~ %s: %d %d %s\n", s, p, full, part, part ? sm.str(0).c_str() : "-");
        }
}
