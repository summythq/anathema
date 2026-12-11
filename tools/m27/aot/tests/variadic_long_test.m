// Nil-terminated variadic lists far longer than the 16 stack words the generic bridge copies:
// [NSDictionary initWithObjectsAndKeys:] with 40 pairs and [NSArray arrayWithObjects:] with 60 items (Finder's
// Computer view builds a 31-pair dictionary literal; with the list cut short the callee read on into the x86
// stack and raised NSInvalidArgumentException). Build:
// clang -arch arm64 -O2 -fobjc-arc tests/variadic_long_test.m -framework Foundation
#import <Foundation/Foundation.h>

int main(int argc, char **argv) {
  @autoreleasepool {
    NSDictionary *d = [[NSDictionary alloc] initWithObjectsAndKeys:
      @"v0", @"k0",@"v1", @"k1",@"v2", @"k2",@"v3", @"k3",@"v4", @"k4",@"v5", @"k5",@"v6", @"k6",@"v7", @"k7",@"v8", @"k8",@"v9", @"k9",@"v10", @"k10",@"v11", @"k11",@"v12", @"k12",@"v13", @"k13",@"v14", @"k14",@"v15", @"k15",@"v16", @"k16",@"v17", @"k17",@"v18", @"k18",@"v19", @"k19",@"v20", @"k20",@"v21", @"k21",@"v22", @"k22",@"v23", @"k23",@"v24", @"k24",@"v25", @"k25",@"v26", @"k26",@"v27", @"k27",@"v28", @"k28",@"v29", @"k29",@"v30", @"k30",@"v31", @"k31",@"v32", @"k32",@"v33", @"k33",@"v34", @"k34",@"v35", @"k35",@"v36", @"k36",@"v37", @"k37",@"v38", @"k38",@"v39", @"k39", nil];
    printf("1 %lu %s %s\n", (unsigned long)d.count, [d[@"k7"] UTF8String], [d[@"k39"] UTF8String]);
    NSArray *a = [NSArray arrayWithObjects:
      @"i0",@"i1",@"i2",@"i3",@"i4",@"i5",@"i6",@"i7",@"i8",@"i9",@"i10",@"i11",@"i12",@"i13",@"i14",@"i15",@"i16",@"i17",@"i18",@"i19",@"i20",@"i21",@"i22",@"i23",@"i24",@"i25",@"i26",@"i27",@"i28",@"i29",@"i30",@"i31",@"i32",@"i33",@"i34",@"i35",@"i36",@"i37",@"i38",@"i39",@"i40",@"i41",@"i42",@"i43",@"i44",@"i45",@"i46",@"i47",@"i48",@"i49",@"i50",@"i51",@"i52",@"i53",@"i54",@"i55",@"i56",@"i57",@"i58",@"i59", nil];
    printf("2 %lu %s %s\n", (unsigned long)a.count, [a[0] UTF8String], [a[59] UTF8String]);
  }
  return 0;
}
