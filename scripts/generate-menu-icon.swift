// Regenerate with: swift scripts/generate-menu-icon.swift
// A separate, transparent template image lets macOS choose the menu-bar tint.
import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

let size = 72
let context = CGContext(data: nil, width: size, height: size,
    bitsPerComponent: 8, bytesPerRow: size * 4,
    space: CGColorSpaceCreateDeviceRGB(),
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
context.translateBy(x: 0, y: CGFloat(size))
context.scaleBy(x: 2, y: -2)
context.setStrokeColor(CGColor(gray: 0, alpha: 1))
context.setLineWidth(4)
context.setLineCap(.round)
context.setLineJoin(.round)
context.move(to: CGPoint(x: 4, y: 11))
context.addCurve(to: CGPoint(x: 13, y: 27),
    control1: CGPoint(x: 7, y: 11), control2: CGPoint(x: 9, y: 27))
context.addCurve(to: CGPoint(x: 23, y: 9),
    control1: CGPoint(x: 17, y: 27), control2: CGPoint(x: 19, y: 9))
context.addCurve(to: CGPoint(x: 30, y: 20),
    control1: CGPoint(x: 27, y: 9), control2: CGPoint(x: 27, y: 20))
context.addCurve(to: CGPoint(x: 33, y: 17),
    control1: CGPoint(x: 31, y: 20), control2: CGPoint(x: 32, y: 18))
context.strokePath()
let output = URL(fileURLWithPath: "src-tauri/icons/tray-template.png")
let destination = CGImageDestinationCreateWithURL(output as CFURL,
    UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(destination, context.makeImage()!, nil)
precondition(CGImageDestinationFinalize(destination), "Could not write menu icon")
