const CALLS: &[&str] = &[
    "Windows.UI.Core.CoreDispatcher::{RunAsync}",
    "Windows.UI.Core.CoreDispatcherPriority",
    "Windows.UI.Core.DispatchedHandler",
    "Windows.UI.Core.VisibilityChangedEventArgs::{}",
    "Windows.UI.Xaml.Window::{Current, Content, Dispatcher, Visible, VisibilityChanged}",
    "Windows.UI.Xaml.WindowVisibilityChangedEventHandler",
    "Windows.UI.Xaml.DependencyObject::{}",
    "Windows.UI.Xaml.UIElement::{Visibility}",
    "Windows.UI.Xaml.FrameworkElement::{Name, FindName, IsLoaded}",
    "Windows.UI.Xaml.Visibility",
    "Windows.UI.Xaml.RoutedEventHandler",
    "Windows.UI.Xaml.DispatcherTimer::{CreateInstance, Interval, Tick, Start, Stop}",
    "Windows.UI.Xaml.Controls.Border::{Child, Background}",
    "Windows.UI.Xaml.Controls.Control::{IsEnabled}",
    "Windows.UI.Xaml.Controls.Grid::{SetRowSpan, SetColumnSpan}",
    "Windows.UI.Xaml.Controls.Panel::{Children}",
    "Windows.UI.Xaml.Controls.TextBlock::{Text}",
    "Windows.UI.Xaml.Controls.FontIcon::{Glyph}",
    "Windows.UI.Xaml.Controls.Image::{Source}",
    "Windows.UI.Xaml.Media.ImageBrush::{ImageSource}",
    "Windows.UI.Xaml.Controls.Primitives.ButtonBase::{Click}",
    "Windows.UI.Xaml.Media.Imaging.BitmapImage::{CreateInstance}",
    "Windows.UI.Xaml.Media.Imaging.BitmapSource::{SetSourceAsync}",
    "Windows.Storage.Streams.IRandomAccessStream::{}",
    "Windows.UI.Xaml.Media.VisualTreeHelper::{GetChildrenCount, GetChild}",
    "Windows.UI.Xaml.Markup.XamlReader::{Load}",
    "Windows.UI.Xaml.Automation.AutomationProperties::{SetName}",
    "CallNextHookEx",
    "CoIncrementMTAUsage",
    "CreateRandomAccessStreamOverStream",
    "SHCreateMemStream",
    "CWPSTRUCT",
    "RegisterWindowMessageW",
    "GetModuleHandleExW",
    "GetNamedPipeServerProcessId",
];

fn main() {
    let output = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/bindings.rs");
    let mut bindgen = windows_bindgen::builder();
    if let Some(metadata) = std::env::args().nth(1) {
        bindgen.input(metadata).input_default();
    }
    let changed = bindgen.filters(CALLS.iter().copied()).output(output).write();
    println!("{output}: {}", if changed { "written" } else { "already up to date" });
}
